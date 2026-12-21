//! Output background state, independent of windows/workspaces and GL resources.
use super::{
    LingxiState,
    outputs::OutputId,
    wallpaper_loader::{DecodedWallpaper, Job, Worker},
};
use crate::config::wallpaper::WallpaperConfig;
use smithay::{backend::renderer::element::Id, reexports::calloop::LoopSignal};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

pub(crate) struct Binding {
    pub style: WallpaperConfig,
    pub active: Option<Arc<DecodedWallpaper>>,
    pub image_id: Id,
    pub color_id: Id,
    pub commit: usize,
    upload_error: Option<String>,
}
struct Asset {
    generation: u64,
    candidate: Option<Arc<DecodedWallpaper>>,
    loading: bool,
    error: Option<String>,
}
#[derive(Default)]
pub(crate) struct Wallpapers {
    pub bindings: HashMap<OutputId, Binding>,
    assets: HashMap<PathBuf, Asset>,
    worker: Option<Worker>,
    generation: u64,
    /// Explicit reload retries GPU failures even if the file is unchanged.
    pub retry_epoch: u64,
    solid_fallback: bool,
}
impl Wallpapers {
    /// Login presentation discards displaced images and uses its configured
    /// solid fallback; desktop wallpaper retains its previous successful image.
    pub(crate) fn use_solid_fallback(&mut self) {
        self.solid_fallback = true;
    }
    pub fn configure(
        &mut self,
        desired: Vec<(OutputId, WallpaperConfig)>,
        recheck: bool,
        wake: &LoopSignal,
    ) {
        let ids: HashSet<_> = desired.iter().map(|(id, _)| *id).collect();
        self.bindings.retain(|id, _| ids.contains(id));
        for (id, style) in desired {
            let entry = self.bindings.entry(id).or_insert_with(|| Binding {
                style: style.clone(),
                active: None,
                image_id: Id::new(),
                color_id: Id::new(),
                commit: 0,
                upload_error: None,
            });
            if entry.style != style {
                if self.solid_fallback && entry.style.image_path() != style.image_path() {
                    entry.active = None;
                }
                entry.commit += 1;
                entry.style = style;
                entry.upload_error = None;
            }
            if entry.style.image_path().is_none() && entry.active.take().is_some() {
                entry.commit += 1;
            }
        }
        let paths: HashSet<_> = self
            .bindings
            .values()
            .filter_map(|b| b.style.image_path().cloned())
            .collect();
        assert!(paths.len() <= super::wallpaper_loader::MAX_PATHS);
        self.assets.retain(|path, _| paths.contains(path));
        let mut jobs = Vec::new();
        if recheck {
            self.retry_epoch += 1;
        }
        for path in paths {
            if recheck || !self.assets.contains_key(&path) {
                self.generation += 1;
                let previous = self
                    .assets
                    .get(&path)
                    .and_then(|a| a.candidate.clone())
                    .or_else(|| {
                        self.bindings
                            .values()
                            .filter_map(|b| b.active.as_ref())
                            .find(|a| a.path == path)
                            .cloned()
                    });
                self.assets.insert(
                    path.clone(),
                    Asset {
                        generation: self.generation,
                        candidate: None,
                        loading: true,
                        error: None,
                    },
                );
                jobs.push(Job {
                    path,
                    generation: self.generation,
                    previous,
                });
            }
        }
        if self.worker.is_none() && !jobs.is_empty() {
            match Worker::new(wake.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    for asset in self.assets.values_mut() {
                        asset.loading = false;
                        asset.error = Some(error.clone());
                    }
                    return;
                }
            }
        }
        if let Some(worker) = &self.worker {
            worker.configure(
                self.assets
                    .iter()
                    .map(|(p, a)| (p.clone(), a.generation))
                    .collect(),
                jobs,
            );
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(worker) = &self.worker {
            for (path, ready) in worker.drain() {
                if let Some(asset) = self
                    .assets
                    .get_mut(&path)
                    .filter(|a| a.generation == ready.generation)
                {
                    match ready.result {
                        Ok(image) => {
                            asset.candidate = Some(image);
                        }
                        Err(error) => {
                            tracing::warn!(path = %path.display(), %error, "Wallpaper load failed");
                            asset.error = Some(error);
                            asset.loading = false;
                            if self.solid_fallback {
                                for binding in self
                                    .bindings
                                    .values_mut()
                                    .filter(|b| b.style.image_path() == Some(&path))
                                {
                                    if binding.active.take().is_some() {
                                        binding.commit += 1;
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        changed
    }
    /// Active images come first so context recovery preserves existing content.
    pub fn images(&self) -> Vec<Arc<DecodedWallpaper>> {
        let mut ids = HashSet::new();
        self.bindings
            .values()
            .filter_map(|b| b.active.clone())
            .chain(self.assets.values().filter_map(|a| a.candidate.clone()))
            .filter(|image| ids.insert(image.id))
            .collect()
    }
    /// Publish only successful uploads. Failed candidates remain retryable.
    pub fn uploaded(&mut self, results: &HashMap<u64, Result<(), String>>) -> bool {
        let mut changed = false;
        for binding in self.bindings.values_mut() {
            binding.upload_error = binding
                .active
                .as_ref()
                .and_then(|image| results.get(&image.id))
                .and_then(|r| r.as_ref().err())
                .cloned();
            let Some(asset) = binding
                .style
                .image_path()
                .and_then(|path| self.assets.get_mut(path))
            else {
                continue;
            };
            let Some(candidate) = &asset.candidate else {
                continue;
            };
            let Some(result) = results.get(&candidate.id) else {
                continue;
            };
            asset.loading = false;
            match result {
                Ok(()) => {
                    asset.error = None;
                    binding.upload_error = None;
                    if binding.active.as_ref().map(|i| i.id) != Some(candidate.id) {
                        binding.active = Some(candidate.clone());
                        binding.commit += 1;
                        changed = true;
                    }
                }
                Err(error) => {
                    asset.error = Some(format!("GPU upload failed: {error}"));
                    if self.solid_fallback && binding.active.take().is_some() {
                        binding.commit += 1;
                        changed = true;
                    }
                }
            }
        }
        changed
    }
    pub fn snapshot(&self, id: OutputId) -> serde_json::Value {
        use serde_json::json;
        let Some(binding) = self.bindings.get(&id) else {
            return serde_json::Value::Null;
        };
        let asset = binding
            .style
            .image_path()
            .and_then(|path| self.assets.get(path));
        json!({"desired_path": binding.style.image_path(),
            "active_path": binding.active.as_ref().map(|i| &i.path),
            "active_size": binding.active.as_ref().map(|i| [i.width,i.height]),
            "mode": binding.style.mode, "color": binding.style.color,
            "loading": asset.is_some_and(|a| a.loading),
            "last_error": asset.and_then(|a| a.error.as_ref()).or(binding.upload_error.as_ref())})
    }
}
impl LingxiState {
    pub(crate) fn refresh_wallpapers(&mut self, recheck: bool) {
        let desired = self
            .outputs
            .active_ids()
            .into_iter()
            .filter_map(|id| {
                let output = self.outputs.output(id)?;
                let key = self.outputs.key(id)?;
                let rule = self
                    .config
                    .outputs
                    .iter()
                    .find(|r| r.name == key || r.name == output.name());
                Some((
                    id,
                    self.config
                        .wallpaper
                        .with_override(rule.and_then(|r| r.wallpaper.as_ref())),
                ))
            })
            .collect();
        self.wallpapers
            .configure(desired, recheck, &self.loop_signal);
    }
}

#[cfg(test)]
#[path = "wallpaper_tests.rs"]
mod tests;
