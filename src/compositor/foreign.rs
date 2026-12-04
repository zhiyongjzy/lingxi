//! Cross-client parent handles. Placement remains owned by WindowPolicy.
//!
//! Smithay 0.7's foreign dispatcher calls parent validation while holding the
//! child surface lock, deadlocking for self/cyclic parents. This adapter uses
//! the protocol bindings and shell helpers, with validation outside all locks.
use super::LingxiState;
use smithay::reexports::{
    wayland_protocols::xdg::foreign::zv2::server::{
        zxdg_exported_v2::ZxdgExportedV2,
        zxdg_exporter_v2::{self, ZxdgExporterV2},
        zxdg_imported_v2::{self, ZxdgImportedV2},
        zxdg_importer_v2::{self, ZxdgImporterV2},
    },
    wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        backend::ClientId, protocol::wl_surface::WlSurface,
    },
};
use smithay::wayland::{
    compositor::with_states,
    shell::{is_toplevel_equivalent, is_valid_parent, xdg::XdgToplevelSurfaceData},
};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

pub(crate) struct ExportedData(String);
pub(crate) struct ImportedData(String);
struct Export {
    surface: WlSurface,
    imports: HashSet<ZxdgImportedV2>,
    children: HashMap<WlSurface, ZxdgImportedV2>,
}
#[derive(Default)]
pub(crate) struct ForeignState {
    exports: HashMap<String, Export>,
}
impl ForeignState {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<LingxiState, ZxdgExporterV2, _>(1, ());
        dh.create_global::<LingxiState, ZxdgImporterV2, _>(1, ());
        Self::default()
    }
    fn new_handle(&self) -> std::io::Result<String> {
        loop {
            let mut random = [0u8; 16];
            std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
            let handle: String = random.iter().map(|b| format!("{b:02x}")).collect();
            if !self.exports.contains_key(&handle) {
                return Ok(handle);
            }
        }
    }
}
impl LingxiState {
    fn foreign_parent_changed(&mut self, child: &WlSurface) {
        if let Some(window) = self.window_for_surface(child) {
            self.refresh_window_parent(&window);
        }
    }
    fn clear_foreign_parent(&mut self, child: &WlSurface, parent: &WlSurface) {
        if !child.is_alive() {
            return;
        }
        let changed = with_states(child, |states| {
            let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() else {
                return false;
            };
            let mut role = data.lock().unwrap();
            if role.parent.as_ref() != Some(parent) {
                return false;
            }
            role.parent = None;
            true
        });
        if changed {
            self.foreign_parent_changed(child);
        }
    }
    fn revoke_foreign_export(&mut self, handle: &str) {
        let Some(export) = self.foreign.exports.remove(handle) else {
            return;
        };
        for import in export.imports {
            if import.is_alive() {
                import.destroyed();
            }
        }
        for child in export.children.keys() {
            self.clear_foreign_parent(child, &export.surface);
        }
    }
    pub(crate) fn forget_foreign_surface(&mut self, surface: &WlSurface) {
        let handles: Vec<_> = self
            .foreign
            .exports
            .iter()
            .filter(|(_, export)| export.surface == *surface)
            .map(|(handle, _)| handle.clone())
            .collect();
        for handle in handles {
            self.revoke_foreign_export(&handle);
        }
        for export in self.foreign.exports.values_mut() {
            export.children.remove(surface);
        }
    }
}
macro_rules! manager {
    ($ty:ty) => {
        impl GlobalDispatch<$ty, ()> for LingxiState {
            fn bind(
                _: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                resource: New<$ty>,
                _: &(),
                init: &mut DataInit<'_, Self>,
            ) {
                init.init(resource, ());
            }
        }
    };
}
manager!(ZxdgExporterV2);
manager!(ZxdgImporterV2);

impl Dispatch<ZxdgExporterV2, ()> for LingxiState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgExporterV2,
        request: zxdg_exporter_v2::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_exporter_v2::Request::ExportToplevel { id, surface } = request {
            if !surface.is_alive() || !is_toplevel_equivalent(&surface) {
                init.init(id, ExportedData(String::new()));
                resource.post_error(
                    zxdg_exporter_v2::Error::InvalidSurface,
                    "surface is not an xdg_toplevel",
                );
                return;
            }
            let handle = match state.foreign.new_handle() {
                Ok(handle) => handle,
                Err(error) => {
                    init.init(id, ExportedData(String::new()));
                    tracing::error!(%error, "foreign handle entropy unavailable");
                    resource.post_error(0u32, "cannot create exported handle");
                    return;
                }
            };
            let exported = init.init(id, ExportedData(handle.clone()));
            state.foreign.exports.insert(
                handle.clone(),
                Export {
                    surface,
                    imports: HashSet::new(),
                    children: HashMap::new(),
                },
            );
            exported.handle(handle);
        }
    }
}
impl Dispatch<ZxdgExportedV2, ExportedData> for LingxiState {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZxdgExportedV2,
        _: <ZxdgExportedV2 as Resource>::Request,
        _: &ExportedData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
    fn destroyed(state: &mut Self, _: ClientId, _: &ZxdgExportedV2, data: &ExportedData) {
        state.revoke_foreign_export(&data.0);
    }
}
impl Dispatch<ZxdgImporterV2, ()> for LingxiState {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgImporterV2,
        request: zxdg_importer_v2::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_importer_v2::Request::ImportToplevel { id, handle } = request {
            let imported = init.init(id, ImportedData(handle.clone()));
            if let Some(export) = state.foreign.exports.get_mut(&handle) {
                export.imports.insert(imported);
            } else {
                imported.destroyed();
            }
        }
    }
}
impl Dispatch<ZxdgImportedV2, ImportedData> for LingxiState {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgImportedV2,
        request: zxdg_imported_v2::Request,
        data: &ImportedData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_imported_v2::Request::SetParentOf { surface: child } = request {
            let Some(parent) = state
                .foreign
                .exports
                .get(&data.0)
                .map(|export| export.surface.clone())
            else {
                return;
            };
            // Do not call shell helpers while holding child/parent surface locks.
            if !child.is_alive()
                || !is_toplevel_equivalent(&child)
                || !is_valid_parent(&child, &parent)
            {
                resource.post_error(
                    zxdg_imported_v2::Error::InvalidSurface,
                    "invalid parent relationship",
                );
                return;
            }
            let changed = with_states(&child, |states| {
                let mut role = states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .unwrap()
                    .lock()
                    .unwrap();
                let changed = role.parent.as_ref() != Some(&parent);
                role.parent = Some(parent.clone());
                changed
            });
            for export in state.foreign.exports.values_mut() {
                export.children.remove(&child);
            }
            state
                .foreign
                .exports
                .get_mut(&data.0)
                .unwrap()
                .children
                .insert(child.clone(), resource.clone());
            if changed {
                state.foreign_parent_changed(&child);
            }
        }
    }
    fn destroyed(state: &mut Self, _: ClientId, resource: &ZxdgImportedV2, data: &ImportedData) {
        let Some(export) = state.foreign.exports.get_mut(&data.0) else {
            return;
        };
        export.imports.remove(resource);
        let parent = export.surface.clone();
        let children: Vec<_> = export
            .children
            .iter()
            .filter(|(_, owner)| *owner == resource)
            .map(|(child, _)| child.clone())
            .collect();
        for child in &children {
            export.children.remove(child);
        }
        for child in children {
            state.clear_foreign_parent(&child, &parent);
        }
    }
}
