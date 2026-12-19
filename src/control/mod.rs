//! Versioned commands and snapshots; the transport never owns compositor state.
pub(crate) mod ipc;
use crate::{
    config::{LingxiConfig, ParsedKeyBind, outputs::OutputCapabilities},
    input::Action,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) const VERSION: u32 = 1;
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Query {
    State,
    Windows,
    Workspaces,
    Outputs,
    FocusedWindow,
    Config,
    Notifications,
    Media,
    Version,
}
pub(crate) enum Command {
    Action(Action),
    Query(Query),
}
pub(crate) struct PreparedConfig {
    pub config: LingxiConfig,
    pub binds: Arc<Vec<(ParsedKeyBind, Action)>>,
}
#[derive(Default)]
pub(crate) struct ControlState {
    pub revision: u64,
    pub last_error: Option<String>,
    pub output_error: Option<String>,
    pub socket: Option<std::path::PathBuf>,
    pub trigger: Option<ipc::ReloadTrigger>,
    pub capabilities: Vec<OutputCapabilities>,
}

impl crate::compositor::LingxiState {
    pub(crate) fn control_snapshot(&self, query: Query) -> Value {
        let focused = self
            .focused_window()
            .and_then(|window| self.window_id(&window))
            .map(|id| id.0);
        let mut windows = self.by_surface.values().map(|record| {
            let surface = record.window.toplevel().unwrap().wl_surface();
            let (title,app_id) = smithay::wayland::compositor::with_states(surface, |states| {
                let role = states.data_map.get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>().unwrap().lock().unwrap();
                (role.title.clone(),role.app_id.clone())
            });
            let geometry = self.is_visible(&record.window).then(||self.space.element_location(&record.window))
                .flatten().map(|location| smithay::utils::Rectangle::new(location,record.window.geometry().size));
            json!({"id":record.id.0,"title":title,"app_id":app_id,
                "workspace":record.workspace+1,"output_id":record.output.map(|id|id.0),
                "parent_id":record.policy.parent.map(|id|id.0),"mapped":record.mapped,
                "visible":self.is_presented(&record.window),"focused":focused==Some(record.id.0),
                "floating":record.policy.floating,"maximized":record.policy.maximized,
                "fullscreen":self.window_layout(&record.window).is_some_and(|layout| layout.fullscreen.as_ref()==Some(&record.window)),
                "geometry":geometry.map(|g|json!({"x":g.loc.x,"y":g.loc.y,"width":g.size.w,"height":g.size.h}))})
        }).collect::<Vec<_>>();
        windows.sort_by_key(|w| w["id"].as_u64());
        let workspaces = self.workspaces.iter().enumerate().map(|(index,workspace)| json!({
            "id":index+1,"active":index==self.active_workspace,"windows":workspace.windows.iter()
                .filter_map(|w|self.window_id(w).map(|id|id.0)).collect::<Vec<_>>()
        })).collect::<Vec<_>>();
        let mut outputs = self.control.capabilities.iter().map(|cap| {
            let output = self.outputs.get(&cap.key);
            let rect = output.and_then(|o|self.space.output_geometry(o));
            json!({"id":self.outputs.known_id(&cap.key).map(|id|id.0),"key":cap.key,"name":cap.name,
                "connected":true,"enabled":output.is_some(),
                "focused":output.and_then(|o|self.outputs.output_id(o))==self.current_output_id() && output.is_some(),
                "scale":output.map(|o|o.current_scale().fractional_scale()),
                "transform":output.map(|o|crate::config::outputs::OutputTransform::from(cap.base_transform.invert()+o.current_transform())),
                "mode":output.and_then(|o|o.current_mode()).map(mode_json),
                "preferred_mode":mode_json(cap.preferred),
                "modes":cap.modes.iter().copied().map(mode_json).collect::<Vec<_>>(),
                "geometry":rect.map(|r|json!({"x":r.loc.x,"y":r.loc.y,"width":r.size.w,"height":r.size.h}))})
        }).collect::<Vec<_>>();
        // Test harnesses and backends that have not registered control yet.
        if outputs.is_empty() {
            outputs = self.outputs.active_ids().iter().filter_map(|id| self.outputs.output(*id).map(|o| json!({
                "id":id.0,"key":self.outputs.key(*id),"name":o.name(),"enabled":true,"connected":true,
                "scale":o.current_scale().fractional_scale(),"mode":o.current_mode().map(mode_json)
            }))).collect();
        }
        outputs.sort_by_key(|o| o["key"].as_str().unwrap_or("").to_owned());
        for output in &mut outputs {
            output["wallpaper"] = output["id"]
                .as_u64()
                .map(|id| {
                    self.wallpapers
                        .snapshot(crate::compositor::outputs::OutputId(id))
                })
                .unwrap_or(Value::Null);
        }
        let config = json!({"revision":self.control.revision,"path":self.config.source_path,
            "last_error":self.control.last_error,"output_error":self.control.output_error,"socket":self.control.socket,
            "wallpaper":self.config.wallpaper,"notifications":self.config.notifications,"media":self.config.media,
            "capture":{"trusted_executables":self.config.capture.trusted_executables,
                "authorized_executables":self.config.capture.trusted_executables.iter()
                    .filter(|path|self.capture.policy.includes_path(std::path::Path::new(path)))
                    .collect::<Vec<_>>()}});
        match query {
            Query::Windows => json!(windows),
            Query::Workspaces => json!(workspaces),
            Query::Outputs => json!(outputs),
            Query::FocusedWindow => focused
                .and_then(|id| windows.into_iter().find(|w| w["id"].as_u64() == Some(id)))
                .unwrap_or(Value::Null),
            Query::Config => config,
            Query::Notifications => self.notification_snapshot(),
            Query::Media => self.media_snapshot(),
            Query::Version => json!({"protocol":VERSION,"version":env!("CARGO_PKG_VERSION")}),
            Query::State => json!({"windows":windows,"workspaces":workspaces,"outputs":outputs,
                "focused_window":focused,"active_workspace":self.active_workspace+1,"showing_desktop":self.showing_desktop(),"locked":self.locked,"lock":self.lock_snapshot(),"config":config,"clipboard":self.clipboard.snapshot(),"notifications":self.notification_snapshot(),"media":self.media_snapshot(),
                "capture":{"selecting":self.capture.selection.is_some(),"phase":self.capture.selection.as_ref().map(|s|s.phase.name()),"pending_screenshots":self.capture.pending.len(),"editors":self.capture.editor_pids.len(),"sessions":self.capture.protocol.sessions.len(),"pending_frames":self.capture.protocol.pending.len(),"dmabuf_device":self.capture.protocol.device,"dmabuf_formats":self.capture.protocol.formats.len(),"clipboard_image":self.clipboard.bytes("image/png").is_some()}}),
        }
    }
}
fn mode_json(mode: smithay::output::Mode) -> Value {
    json!({"width":mode.size.w,"height":mode.size.h,"refresh_millihz":mode.refresh})
}
