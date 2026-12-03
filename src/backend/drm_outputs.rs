//! Connector discovery and one explicit KMS resource-generation boundary.
use super::{
    drm_backend::{DrmData, OutputSurface, drain_old_events},
    frame::FrameSchedule,
    output_lifecycle::{CrtcCandidate, assign_crtcs},
};
use smithay::{
    backend::{
        allocator::gbm::{GbmAllocator, GbmBufferFlags},
        drm::GbmBufferedSurface,
        renderer::damage::OutputDamageTracker,
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::drm::control::{Device, Mode, ModeTypeFlags, connector, crtc, property},
    utils::Transform,
};
use std::{io, time::Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScanoutPlan {
    pub key: String,
    pub name: String,
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub mode: Mode,
    pub modes: Vec<Mode>,
    pub physical_size: (u32, u32),
    pub subpixel: connector::SubPixel,
}

pub(crate) struct ConnectorSnapshot {
    pub plans: Vec<ScanoutPlan>,
    links: Vec<(connector::Handle, property::Handle, u64)>,
    retry: bool,
}

/// Read-only probing is generic over drm-rs Device: tests can open a normal
/// card FD without creating a Smithay device or taking DRM master ownership.
pub(crate) fn scan_connectors<D: Device>(
    device: &D,
    device_id: u64,
    previous: &[ScanoutPlan],
) -> io::Result<ConnectorSnapshot> {
    let resources = device.resource_handles()?;
    let mut connectors = Vec::new();
    let mut links = Vec::new();
    let mut retry = false;
    for &handle in resources.connectors() {
        let info = device.get_connector(handle, true)?;
        if info.state() != connector::State::Connected {
            continue;
        }
        let key = format!("{device_id}:{}", info);
        let previous = previous.iter().find(|plan| plan.key == key);
        let mode = previous
            .map(|plan| plan.mode)
            .filter(|mode| info.modes().contains(mode))
            .or_else(|| {
                info.modes()
                    .iter()
                    .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
                    .copied()
            })
            .or_else(|| info.modes().first().copied());
        let Some(mode) = mode else {
            retry = true;
            continue;
        };
        let mut compatible = Vec::new();
        let mut preferred = previous.map(|p| p.crtc);
        for &encoder in info.encoders() {
            let encoder_info = device.get_encoder(encoder)?;
            for crtc in resources.filter_crtcs(encoder_info.possible_crtcs()) {
                if !compatible.contains(&crtc) {
                    compatible.push(crtc);
                }
            }
            if preferred.is_none() && Some(encoder) == info.current_encoder() {
                preferred = encoder_info.crtc();
            }
        }
        compatible.sort_by_key(|handle| u32::from(*handle));
        let properties = device.get_properties(handle)?;
        for (&property, &value) in properties.iter() {
            let info = device.get_property(property)?;
            if info.name().to_bytes() != b"link-status" {
                continue;
            }
            if let property::ValueType::Enum(values) = info.value_type() {
                let bad = values
                    .get_value_from_raw_value(value)
                    .is_some_and(|v| v.name().to_bytes().eq_ignore_ascii_case(b"bad"));
                if bad {
                    if let Some(good) = values
                        .values()
                        .1
                        .iter()
                        .find(|v| v.name().to_bytes().eq_ignore_ascii_case(b"good"))
                    {
                        links.push((handle, property, good.value()));
                    } else {
                        return Err(io::Error::other("link-status BAD has no GOOD value"));
                    }
                }
            }
        }
        connectors.push((
            key,
            info,
            mode,
            CrtcCandidate {
                compatible,
                preferred,
            },
        ));
    }
    connectors.sort_by(|a, b| a.0.cmp(&b.0));
    let candidates = connectors
        .iter()
        .map(|entry| CrtcCandidate {
            compatible: entry.3.compatible.clone(),
            preferred: entry.3.preferred,
        })
        .collect::<Vec<_>>();
    let assignments = assign_crtcs(&candidates);
    let mut plans = Vec::new();
    for ((key, info, mode, _), crtc) in connectors.into_iter().zip(assignments) {
        let Some(crtc) = crtc else {
            tracing::warn!(connector=%info,"no compatible unused CRTC for connector");
            continue;
        };
        plans.push(ScanoutPlan {
            key,
            name: info.to_string(),
            connector: info.handle(),
            crtc,
            mode,
            modes: info.modes().to_vec(),
            physical_size: info.size().unwrap_or((0, 0)),
            subpixel: info.subpixel(),
        });
    }
    Ok(ConnectorSnapshot {
        plans,
        links,
        retry,
    })
}

fn output_mode(mode: Mode) -> OutputMode {
    OutputMode {
        size: (i32::from(mode.size().0), i32::from(mode.size().1)).into(),
        refresh: (mode.vrefresh() * 1000) as i32,
    }
}

impl DrmData {
    pub(crate) fn pause_outputs(&mut self) {
        self.lifecycle.pause();
        self.disable_input();
        self.drm_device.pause();
        for surface in &mut self.surfaces {
            surface.schedule.suspend();
            surface.surface.take();
        }
    }
    pub(crate) fn remove_render_device(&mut self) {
        self.lifecycle.removed();
        self.disable_input();
        self.drm_device.pause();
        self.surfaces.clear();
        self.state.reconcile_outputs(Vec::new());
        tracing::error!("render GPU removed; outputs withdrawn, renderer migration is unavailable");
    }
    fn disable_input(&mut self) {
        self.state.suspend_shortcuts();
        self.state.end_drag();
        self.state.clear_pointer_focus();
        if self.input_enabled {
            self.libinput.suspend();
            self.input_enabled = false;
        }
    }
    fn enable_input(&mut self) -> Result<(), io::Error> {
        if !self.input_enabled {
            self.libinput
                .resume()
                .map_err(|error| io::Error::other(format!("libinput resume: {error:?}")))?;
            self.input_enabled = true;
        }
        self.state.resume_input();
        self.state.restore_workspace_focus();
        Ok(())
    }

    pub(crate) fn update_outputs_if_due(&mut self) {
        let now = Instant::now();
        if !self.lifecycle.ready(now) {
            return;
        }
        if let Err(error) = self.update_outputs() {
            tracing::warn!(%error,"output configuration failed; retry scheduled");
            self.lifecycle.failed(Instant::now());
        }
    }

    fn update_outputs(&mut self) -> io::Result<()> {
        let previous = self
            .surfaces
            .iter()
            .map(|surface| surface.plan.clone())
            .collect::<Vec<_>>();
        // A disabled seat's FD cannot be queried until libseat has returned it.
        // Activation here does not modeset; the generation barrier below does.
        if !self.drm_device.is_active() {
            self.drm_device
                .activate(false)
                .map_err(|e| io::Error::other(format!("DRM activate: {e}")))?;
        }
        let snapshot = scan_connectors(&self.drm_device, self.drm_device.device_id(), &previous)?;
        if self.lifecycle.initialized
            && !self.lifecycle.force_reset
            && previous == snapshot.plans
            && snapshot.links.is_empty()
        {
            self.lifecycle.complete(snapshot.retry, Instant::now());
            return Ok(());
        }
        self.lifecycle.invalidated();
        self.disable_input();
        // Dropping inactive surfaces cannot perform stale connector ioctls.
        self.drm_device.pause();
        for surface in &mut self.surfaces {
            surface.schedule.suspend();
            surface.surface.take();
        }
        let mut schedules = self
            .surfaces
            .drain(..)
            .map(|surface| (surface.plan.key, surface.schedule))
            .collect::<std::collections::HashMap<_, _>>();
        let reset = self
            .drm_device
            .activate(true)
            .map_err(|e| io::Error::other(format!("DRM reset: {e}")))
            .and_then(|()| drain_old_events(&self.drm_device));
        if let Err(error) = reset {
            self.state.reconcile_outputs(Vec::new());
            return Err(error);
        }
        for (connector, property, good) in &snapshot.links {
            if let Err(error) = self.drm_device.set_property(*connector, *property, *good) {
                self.state.reconcile_outputs(Vec::new());
                return Err(error);
            }
        }
        let formats = self.renderer.egl_context().dmabuf_render_formats().clone();
        let colors = &[
            smithay::reexports::drm::buffer::DrmFourcc::Argb8888,
            smithay::reexports::drm::buffer::DrmFourcc::Xrgb8888,
        ];
        let mut desired = Vec::new();
        let mut retry = snapshot.retry;
        let mut x = 0i32;
        for plan in snapshot.plans {
            let resource = self
                .drm_device
                .create_surface(plan.crtc, plan.mode, &[plan.connector])
                .map_err(|e| io::Error::other(format!("DRM surface {}: {e}", plan.name)))
                .and_then(|surface| {
                    GbmBufferedSurface::new(
                        surface,
                        GbmAllocator::new(
                            self.gbm.clone(),
                            GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
                        ),
                        colors,
                        formats.clone(),
                    )
                    .map_err(|e| io::Error::other(format!("GBM surface {}: {e}", plan.name)))
                });
            let surface = match resource {
                Ok(surface) => surface,
                Err(error) => {
                    tracing::warn!(%error,"connector resource preparation failed");
                    retry = true;
                    continue;
                }
            };
            let physical_size = (plan.physical_size.0 as i32, plan.physical_size.1 as i32).into();
            let output = self
                .state
                .outputs
                .get(&plan.key)
                .filter(|output| output.physical_properties().size == physical_size)
                .cloned()
                .unwrap_or_else(|| {
                    Output::new(
                        plan.name.clone(),
                        PhysicalProperties {
                            size: physical_size,
                            subpixel: Subpixel::Unknown,
                            make: "DRM".into(),
                            model: plan.name.clone(),
                        },
                    )
                });
            for old in output.modes() {
                if !plan.modes.iter().any(|mode| output_mode(*mode) == old) {
                    output.delete_mode(old);
                }
            }
            for &mode in &plan.modes {
                output.add_mode(output_mode(mode));
            }
            let mode = output_mode(plan.mode);
            output.set_preferred(
                plan.modes
                    .iter()
                    .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
                    .copied()
                    .map(output_mode)
                    .unwrap_or(mode),
            );
            output.change_current_state(
                Some(mode),
                Some(Transform::Normal),
                Some(Scale::Integer(1)),
                Some((x, 0).into()),
            );
            x = x.saturating_add(mode.size.w);
            desired.push((plan.key.clone(), output.clone()));
            let now = Instant::now();
            let mut schedule = schedules
                .remove(&plan.key)
                .unwrap_or_else(|| FrameSchedule::new(mode.refresh, now));
            schedule.set_refresh(mode.refresh, now);
            schedule.resume(now);
            self.surfaces.push(OutputSurface {
                damage_tracker: OutputDamageTracker::from_output(&output),
                schedule,
                output,
                plan,
                surface: Some(surface),
            });
        }
        self.state.reconcile_outputs(desired);
        if let Err(error) = self.enable_input() {
            self.lifecycle.invalidated();
            return Err(error);
        }
        self.lifecycle.complete(retry, Instant::now());
        tracing::info!(
            outputs = self.surfaces.len(),
            retry,
            "output configuration applied"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::MetadataExt,
    };
    struct ReadOnlyDevice(std::fs::File);
    impl AsFd for ReadOnlyDevice {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }
    }
    impl smithay::reexports::drm::Device for ReadOnlyDevice {}
    impl Device for ReadOnlyDevice {}

    #[test]
    #[ignore = "requires an accessible connected DRM card; read-only probing, no DRM master or modeset"]
    fn readonly_drm_connector_discovery_uses_compatible_unique_crtcs() {
        let mut paths = std::fs::read_dir("/dev/dri")
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("card")
            })
            .collect::<Vec<_>>();
        paths.sort();
        let mut found = false;
        for path in paths {
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            let device = ReadOnlyDevice(file);
            let id = device.0.metadata().unwrap().rdev();
            let first = scan_connectors(&device, id, &[]).unwrap();
            if first.plans.is_empty() {
                continue;
            }
            let second = scan_connectors(&device, id, &first.plans).unwrap();
            assert_eq!(first.plans, second.plans);
            let unique = first
                .plans
                .iter()
                .map(|plan| plan.crtc)
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(unique.len(), first.plans.len());
            for plan in first.plans {
                println!(
                    "readonly connector={} mode={:?} crtc={:?}",
                    plan.name, plan.mode, plan.crtc
                );
            }
            found = true;
        }
        assert!(found, "no connected accessible DRM output");
    }
}
