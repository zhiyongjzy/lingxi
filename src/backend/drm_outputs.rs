//! Connector discovery and one explicit KMS resource-generation boundary.
use super::{
    drm_backend::{DrmData, OutputSurface, drain_old_events},
    frame::FrameSchedule,
    output_lifecycle::{CrtcCandidate, assign_crtcs, assign_enabled_crtcs},
};
use crate::config::outputs::{OutputCapabilities, OutputConfig, ResolvedOutput};
use smithay::{
    backend::{
        allocator::gbm::{GbmAllocator, GbmBufferFlags},
        drm::GbmBufferedSurface,
        renderer::damage::OutputDamageTracker,
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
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
    connected: Vec<ConnectedOutput>,
    links: Vec<(connector::Handle, property::Handle, u64)>,
    retry: bool,
}
struct ConnectedOutput {
    key: String,
    name: String,
    mode: Mode,
    modes: Vec<Mode>,
    physical_size: (u32, u32),
    subpixel: connector::SubPixel,
    handle: connector::Handle,
    candidate: CrtcCandidate<crtc::Handle>,
}
impl ConnectedOutput {
    fn plan(&self, crtc: crtc::Handle, mode: Mode) -> ScanoutPlan {
        ScanoutPlan {
            key: self.key.clone(),
            name: self.name.clone(),
            connector: self.connector(),
            crtc,
            mode,
            modes: self.modes.clone(),
            physical_size: self.physical_size,
            subpixel: self.subpixel,
        }
    }
    fn connector(&self) -> connector::Handle {
        self.handle
    }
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
    let connected = connectors
        .iter()
        .map(|(key, info, mode, candidate)| ConnectedOutput {
            key: key.clone(),
            name: info.to_string(),
            handle: info.handle(),
            mode: *mode,
            modes: info.modes().to_vec(),
            physical_size: info.size().unwrap_or((0, 0)),
            subpixel: info.subpixel(),
            candidate: CrtcCandidate {
                compatible: candidate.compatible.clone(),
                preferred: candidate.preferred,
            },
        })
        .collect::<Vec<_>>();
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
        connected,
        links,
        retry,
    })
}

fn output_mode(mode: Mode) -> OutputMode {
    OutputMode {
        size: (i32::from(mode.size().0), i32::from(mode.size().1)).into(),
        refresh: refresh_millihz(
            mode.clock() as u64,
            mode.hsync().2 as u64,
            mode.vsync().2 as u64,
            mode.flags()
                .contains(smithay::reexports::drm::control::ModeFlags::INTERLACE),
            mode.flags()
                .contains(smithay::reexports::drm::control::ModeFlags::DBLSCAN),
            mode.vscan() as u64,
        )
        .unwrap_or_else(|| (mode.vrefresh().saturating_mul(1000)).min(i32::MAX as u32) as i32),
    }
}
fn refresh_millihz(
    clock_khz: u64,
    htotal: u64,
    vtotal: u64,
    interlace: bool,
    doublescan: bool,
    vscan: u64,
) -> Option<i32> {
    if clock_khz == 0 || htotal == 0 || vtotal == 0 {
        return None;
    }
    let numerator = clock_khz
        .checked_mul(1_000_000)?
        .checked_mul(if interlace { 2 } else { 1 })?;
    let denominator = htotal
        .checked_mul(vtotal)?
        .checked_mul(if doublescan { 2 } else { 1 })?
        .checked_mul(vscan.max(1))?;
    let hz = numerator
        .checked_add(denominator / 2)?
        .checked_div(denominator)?;
    i32::try_from(hz).ok().filter(|hz| *hz > 0)
}
fn capabilities(plans: &[ConnectedOutput]) -> Vec<OutputCapabilities> {
    plans
        .iter()
        .map(|plan| OutputCapabilities {
            key: plan.key.clone(),
            name: plan.name.clone(),
            modes: plan.modes.iter().copied().map(output_mode).collect(),
            current: output_mode(plan.mode),
            preferred: plan
                .modes
                .iter()
                .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
                .copied()
                .map(output_mode)
                .unwrap_or_else(|| output_mode(plan.mode)),
            base_transform: Transform::Normal,
        })
        .collect()
}
struct PreparedSurface {
    plan: ScanoutPlan,
    surface: GbmBufferedSurface<GbmAllocator<smithay::backend::drm::DrmDeviceFd>, ()>,
}
enum GenerationOutcome<T> {
    Applied(T),
    Restored(T, io::Error),
    Unavailable(io::Error, io::Error),
}
/// Both resource allocation and input-device resume are part of preparation.
/// No output objects are published before this gate returns a prepared result.
fn prepare_or_restore<T>(mut prepare: impl FnMut(bool) -> io::Result<T>) -> GenerationOutcome<T> {
    match prepare(true) {
        Ok(prepared) => GenerationOutcome::Applied(prepared),
        Err(error) => match prepare(false) {
            Ok(restored) => GenerationOutcome::Restored(restored, error),
            Err(rollback) => GenerationOutcome::Unavailable(error, rollback),
        },
    }
}

impl DrmData {
    pub(crate) fn pause_outputs(&mut self) {
        self.lifecycle.pause();
        self.state.session_lock.display_available = false;
        self.state.invalidate_lock_outputs();
        self.disable_input();
        self.drm_device.pause();
        for surface in &mut self.surfaces {
            surface.schedule.suspend();
            surface.surface.take();
        }
    }
    pub(crate) fn remove_render_device(&mut self) {
        self.lifecycle.removed();
        self.state.session_lock.display_available = false;
        self.state.invalidate_lock_outputs();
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
    fn resume_input_device(&mut self) -> Result<(), io::Error> {
        if !self.input_enabled {
            self.libinput
                .resume()
                .map_err(|error| io::Error::other(format!("libinput resume: {error:?}")))?;
            self.input_enabled = true;
        }
        Ok(())
    }
    fn resume_input_state(&mut self) {
        self.state.session_lock.display_available = true;
        self.state.invalidate_lock_outputs();
        self.state.resume_input();
        self.state.restore_workspace_focus();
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
        self.apply_output_rules(&self.state.config.outputs.clone(), false)
    }

    /// Syntax/mode/layout resolution precedes resource mutation. Explicit reload
    /// errors reject the candidate; discovery can fall back for a future rule.
    pub(crate) fn apply_output_rules(
        &mut self,
        rules: &[OutputConfig],
        strict: bool,
    ) -> io::Result<()> {
        let previous = self
            .surfaces
            .iter()
            .map(|surface| surface.plan.clone())
            .collect::<Vec<_>>();
        if !self.drm_device.is_active() {
            self.drm_device
                .activate(false)
                .map_err(|e| io::Error::other(format!("DRM activate: {e}")))?;
        }
        let mut snapshot =
            scan_connectors(&self.drm_device, self.drm_device.device_id(), &previous)?;
        let caps = capabilities(&snapshot.connected);
        let (mut resolved, mut warning) = match crate::config::outputs::resolve(rules, &caps) {
            Ok(plan) => (plan, None),
            Err(error) if strict => return Err(io::Error::other(error)),
            Err(error) => {
                let mut fallback = rules.to_vec();
                // A rule may have been loaded before this connector existed.
                // Retain valid scale/enablement and existing display positions.
                for cap in &caps {
                    let mut matched = fallback
                        .iter()
                        .enumerate()
                        .filter(|(_, rule)| rule.name == cap.key || rule.name == cap.name)
                        .map(|(i, _)| i)
                        .collect::<Vec<_>>();
                    if matched.len() > 1 {
                        matched.sort_by_key(|i| fallback[*i].name != cap.name);
                        let keep = matched[0];
                        for i in matched.into_iter().filter(|i| *i != keep).rev() {
                            fallback.remove(i);
                        }
                    }
                    for rule in fallback
                        .iter_mut()
                        .filter(|rule| rule.name == cap.key || rule.name == cap.name)
                    {
                        if crate::config::outputs::resolve(
                            std::slice::from_ref(rule),
                            std::slice::from_ref(cap),
                        )
                        .is_err()
                        {
                            rule.mode = None;
                        }
                        rule.position = self.state.outputs.get(&cap.key).map(|output| {
                            let loc = output.current_location();
                            [loc.x, loc.y]
                        });
                    }
                }
                let plan = crate::config::outputs::resolve(&fallback, &caps)
                    .or_else(|_| {
                        for rule in &mut fallback {
                            rule.position = None;
                        }
                        crate::config::outputs::resolve(&fallback, &caps)
                    })
                    .map_err(io::Error::other)?;
                tracing::warn!(%error,"Output discovery used available-mode/automatic-position fallback");
                (plan, Some(error))
            }
        };
        let candidates = snapshot
            .connected
            .iter()
            .map(|connected| CrtcCandidate {
                compatible: connected.candidate.compatible.clone(),
                preferred: connected.candidate.preferred,
            })
            .collect::<Vec<_>>();
        let enabled = snapshot
            .connected
            .iter()
            .map(|connected| {
                resolved
                    .iter()
                    .any(|entry| entry.key == connected.key && entry.enabled)
            })
            .collect::<Vec<_>>();
        let assignments = assign_enabled_crtcs(&candidates, &enabled);
        let unassigned = enabled
            .iter()
            .zip(&assignments)
            .any(|(enabled, assigned)| *enabled && assigned.is_none());
        if unassigned {
            let error = "Not enough compatible CRTCs for the enabled displays";
            if strict {
                return Err(io::Error::other(error));
            }
            warning =
                Some(warning.map_or_else(|| error.to_owned(), |prior| format!("{prior}; {error}")));
            tracing::warn!(
                "Not enough compatible CRTCs; publishing the available enabled displays"
            );
            for (connected, assignment) in snapshot.connected.iter().zip(&assignments) {
                if assignment.is_none() {
                    resolved
                        .iter_mut()
                        .find(|entry| entry.key == connected.key)
                        .unwrap()
                        .enabled = false;
                }
            }
        }
        snapshot.plans = snapshot
            .connected
            .iter()
            .zip(assignments)
            .filter_map(|(connected, crtc)| {
                let crtc = crtc?;
                let selected = resolved
                    .iter()
                    .find(|entry| entry.key == connected.key)
                    .unwrap()
                    .mode;
                let mode = connected
                    .modes
                    .iter()
                    .find(|m| output_mode(**m) == selected)
                    .copied()
                    .unwrap_or(connected.mode);
                Some(connected.plan(crtc, mode))
            })
            .collect();
        snapshot.links.retain(|(connector, _, _)| {
            snapshot
                .plans
                .iter()
                .any(|plan| plan.connector == *connector)
        });
        if self.lifecycle.initialized
            && !self.lifecycle.force_reset
            && previous == snapshot.plans
            && snapshot.links.is_empty()
        {
            self.state.control.capabilities = caps;
            self.state.control.output_error = warning;
            self.publish_logical_outputs(&resolved);
            self.lifecycle.complete(snapshot.retry, Instant::now());
            return Ok(());
        }
        let old_geometry = self
            .surfaces
            .iter()
            .map(|surface| ResolvedOutput {
                key: surface.plan.key.clone(),
                enabled: true,
                mode: output_mode(surface.plan.mode),
                scale: surface.output.current_scale().fractional_scale(),
                transform: surface.output.current_transform(),
                position: surface.output.current_location(),
            })
            .collect::<Vec<_>>();
        let old_caps = self.state.control.capabilities.clone();
        self.lifecycle.invalidated();
        self.state.session_lock.display_available = false;
        self.state.invalidate_lock_outputs();
        self.disable_input();
        self.drm_device.pause();
        let old_surfaces = std::mem::take(&mut self.surfaces);
        let schedules = old_surfaces
            .into_iter()
            .map(|mut surface| {
                surface.schedule.suspend();
                surface.surface.take();
                (surface.plan.key, surface.schedule)
            })
            .collect::<std::collections::HashMap<_, _>>();
        let outcome = prepare_or_restore(|candidate| {
            let prepared = if candidate {
                self.prepare_generation(&snapshot.plans, &snapshot.links)?
            } else {
                self.prepare_generation(&previous, &[])?
            };
            self.resume_input_device()?;
            Ok(prepared)
        });
        match outcome {
            GenerationOutcome::Applied(prepared) => {
                self.publish_generation(prepared, &resolved, caps, schedules);
                self.state.control.output_error = warning;
                self.resume_input_state();
                self.lifecycle.complete(snapshot.retry, Instant::now());
                Ok(())
            }
            GenerationOutcome::Restored(restored, candidate_error) => {
                // A same-CRTC candidate needs the old surface released. Rebuild
                // the last applied plans rather than claim old FDs stayed valid.
                self.publish_generation(restored, &old_geometry, old_caps, schedules);
                self.resume_input_state();
                self.lifecycle.complete(false, Instant::now());
                Err(io::Error::other(format!(
                    "{candidate_error}; previous display configuration restored"
                )))
            }
            GenerationOutcome::Unavailable(candidate_error, rollback_error) => {
                self.drm_device.pause();
                self.surfaces.clear();
                self.state.reconcile_outputs(Vec::new());
                self.lifecycle.invalidated();
                self.lifecycle.failed(Instant::now());
                Err(io::Error::other(format!(
                    "{candidate_error}; restoring old displays failed: {rollback_error}; recovery pending"
                )))
            }
        }
    }

    fn prepare_generation(
        &mut self,
        plans: &[ScanoutPlan],
        links: &[(connector::Handle, property::Handle, u64)],
    ) -> io::Result<Vec<PreparedSurface>> {
        self.drm_device.pause();
        self.drm_device
            .activate(true)
            .map_err(|e| io::Error::other(format!("DRM reset: {e}")))?;
        drain_old_events(&self.drm_device)?;
        for &(connector, property, value) in links {
            self.drm_device.set_property(connector, property, value)?;
        }
        let formats = self.renderer.egl_context().dmabuf_render_formats().clone();
        let colors = &[
            smithay::reexports::drm::buffer::DrmFourcc::Argb8888,
            smithay::reexports::drm::buffer::DrmFourcc::Xrgb8888,
        ];
        let mut prepared = Vec::new();
        for plan in plans {
            let surface = self
                .drm_device
                .create_surface(plan.crtc, plan.mode, &[plan.connector])
                .map_err(|e| io::Error::other(format!("DRM surface {}: {e}", plan.name)))?;
            let surface = GbmBufferedSurface::new(
                surface,
                GbmAllocator::new(
                    self.gbm.clone(),
                    GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
                ),
                colors,
                formats.clone(),
            )
            .map_err(|e| io::Error::other(format!("GBM surface {}: {e}", plan.name)))?;
            prepared.push(PreparedSurface {
                plan: plan.clone(),
                surface,
            });
        }
        Ok(prepared)
    }

    fn publish_generation(
        &mut self,
        prepared: Vec<PreparedSurface>,
        resolved: &[ResolvedOutput],
        caps: Vec<OutputCapabilities>,
        mut schedules: std::collections::HashMap<String, FrameSchedule>,
    ) {
        let mut desired = Vec::new();
        for prepared in prepared {
            let plan = prepared.plan;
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
                caps.iter()
                    .find(|cap| cap.key == plan.key)
                    .map_or(mode, |cap| cap.preferred),
            );
            let entry = resolved.iter().find(|entry| entry.key == plan.key).unwrap();
            output.change_current_state(
                Some(mode),
                Some(entry.transform),
                Some(entry.scale()),
                Some(entry.position),
            );
            let now = Instant::now();
            let mut schedule = schedules
                .remove(&plan.key)
                .unwrap_or_else(|| FrameSchedule::new(mode.refresh, now));
            schedule.set_refresh(mode.refresh, now);
            schedule.resume(now);
            self.surfaces.push(OutputSurface {
                damage_tracker: OutputDamageTracker::from_output(&output),
                schedule,
                output: output.clone(),
                plan: plan.clone(),
                surface: Some(prepared.surface),
            });
            desired.push((plan.key, output));
        }
        self.state.control.capabilities = caps;
        self.state.reconcile_outputs(desired);
    }

    fn publish_logical_outputs(&mut self, resolved: &[ResolvedOutput]) {
        if self.state.output_plan_matches(resolved) {
            return;
        }
        let mut desired = Vec::new();
        for entry in resolved.iter().filter(|entry| entry.enabled) {
            let surface = self
                .surfaces
                .iter_mut()
                .find(|surface| surface.plan.key == entry.key)
                .unwrap();
            surface.output.change_current_state(
                Some(entry.mode),
                Some(entry.transform),
                Some(entry.scale()),
                Some(entry.position),
            );
            surface.damage_tracker = OutputDamageTracker::from_output(&surface.output);
            desired.push((entry.key.clone(), surface.output.clone()));
        }
        self.state.reconcile_outputs(desired);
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
    fn modeline_refresh_preserves_fractional_hertz_and_scan_flags() {
        assert_eq!(
            refresh_millihz(148_352, 2200, 1125, false, false, 0),
            Some(59_940)
        );
        assert_eq!(
            refresh_millihz(148_500, 2200, 1125, false, false, 0),
            Some(60_000)
        );
        assert_eq!(
            refresh_millihz(74_250, 2200, 1125, true, false, 0),
            Some(60_000)
        );
        assert_eq!(
            refresh_millihz(148_500, 2200, 1125, false, true, 0),
            Some(30_000)
        );
        assert_eq!(
            refresh_millihz(148_500, 2200, 1125, false, false, 2),
            Some(30_000)
        );
        assert_eq!(refresh_millihz(148_500, 0, 1125, false, false, 0), None);
        assert_eq!(refresh_millihz(u64::MAX, 2200, 1125, false, false, 0), None);
    }
    #[test]
    fn candidate_resource_or_input_failure_prepares_old_generation_before_publish() {
        for fault in [
            "candidate GBM allocation failed",
            "candidate input resume failed",
        ] {
            let mut stages = Vec::new();
            let outcome = prepare_or_restore(|candidate| {
                stages.push(candidate);
                if candidate {
                    Err(io::Error::other(fault))
                } else {
                    Ok("old generation")
                }
            });
            assert_eq!(stages, vec![true, false]);
            assert!(
                matches!(outcome,GenerationOutcome::Restored("old generation",error) if error.to_string()==fault)
            );
        }
    }
    #[test]
    fn failed_old_generation_is_unavailable_and_success_never_rolls_back() {
        let mut stages = Vec::new();
        assert!(matches!(prepare_or_restore::<()>(|candidate| {
            stages.push(candidate); Err(io::Error::other(if candidate {"candidate"} else {"old"}))
        }),GenerationOutcome::Unavailable(candidate,old) if candidate.to_string()=="candidate"&&old.to_string()=="old"));
        assert_eq!(stages, vec![true, false]);
        let mut calls = 0;
        assert!(matches!(
            prepare_or_restore(|candidate| {
                assert!(candidate);
                calls += 1;
                Ok(42)
            }),
            GenerationOutcome::Applied(42)
        ));
        assert_eq!(calls, 1);
    }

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
