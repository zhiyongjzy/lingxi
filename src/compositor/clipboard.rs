//! One volatile clipboard item shared by native applications, screenshots and data control.
use super::{
    ClientState, LingxiState,
    clipboard_io::{self, Io, Lease, ReadJob},
};
use crate::{config::ClipboardConfig, security::ExecutablePolicy};
use smithay::{
    input::Seat,
    reexports::{
        calloop::channel::Sender,
        wayland_server::{Client, backend::DisconnectReason},
    },
    wayland::selection::{
        SelectionSource, SelectionTarget,
        data_device::{request_data_device_client_selection, set_data_device_selection},
    },
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

pub struct Item {
    pub(super) formats: BTreeMap<String, Arc<Vec<u8>>>,
    pub(super) _lease: Lease,
}
pub(crate) type SelectionData = Option<Weak<Item>>;
pub(crate) enum ClipboardEvent {
    Read {
        generation: u64,
        mime_types: Vec<String>,
        seat: Seat<LingxiState>,
    },
    Ready {
        generation: u64,
        result: Result<Arc<Item>, String>,
    },
}
pub(crate) struct Clipboard {
    pub generation: u64,
    pub sender: Option<Sender<ClipboardEvent>>,
    pub policy: ExecutablePolicy,
    pub clients: std::cell::RefCell<Vec<Client>>,
    pub(super) io: Io,
    pub(super) item: Option<Arc<Item>>,
}
impl Clipboard {
    pub fn new(config: &ClipboardConfig) -> Self {
        let policy = ExecutablePolicy::from_paths(
            &config.trusted_executables,
            "clipboard.trusted_executables",
        )
        .unwrap_or_else(|error| {
            tracing::error!(%error);
            ExecutablePolicy::default()
        });
        Self {
            generation: 0,
            sender: None,
            policy,
            clients: Default::default(),
            io: Io::new(),
            item: None,
        }
    }
    pub fn advance(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.io.cancel_reads(self.generation);
        self.generation
    }
    pub fn bytes(&self, mime: &str) -> Option<&Arc<Vec<u8>>> {
        self.item.as_ref()?.formats.get(mime)
    }
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({"cached":self.item.is_some(),"mime_types":self.item.as_ref().map(|item|item.formats.keys().collect::<Vec<_>>()).unwrap_or_default(),"bytes":self.item.as_ref().map(|item|item.formats.values().map(|v|v.len()).sum::<usize>()).unwrap_or_default()})
    }
}
impl LingxiState {
    pub(crate) fn clipboard_changed(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        seat: Seat<Self>,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }
        let generation = self.clipboard.advance();
        self.clipboard.item = None;
        if self.locked {
            return;
        }
        let Some(source) = source else {
            self.clipboard.io.cancel_writes();
            return;
        };
        let Some(sender) = &self.clipboard.sender else {
            return;
        };
        // Smithay calls new_selection BEFORE installing the source. Read it on a later dispatch.
        let _ = sender.send(ClipboardEvent::Read {
            generation,
            mime_types: source.mime_types(),
            seat,
        });
    }
    pub(crate) fn handle_clipboard_event(&mut self, event: ClipboardEvent) {
        if self.locked {
            return;
        }
        match event {
            ClipboardEvent::Read {
                generation,
                mut mime_types,
                seat,
            } => {
                if generation != self.clipboard.generation {
                    return;
                }
                mime_types.sort();
                mime_types.dedup();
                if mime_types.is_empty()
                    || mime_types.len() > 16
                    || mime_types
                        .iter()
                        .any(|mime| mime.is_empty() || mime.len() > 256)
                {
                    tracing::debug!(
                        "clipboard MIME offer exceeds cache limits; source keeps ownership"
                    );
                    return;
                }
                let Some(sender) = self.clipboard.sender.clone() else {
                    return;
                };
                let mut pipes = Vec::new();
                for mime in mime_types {
                    let Ok((read, write)) = clipboard_io::pipe() else {
                        return;
                    };
                    if request_data_device_client_selection(&seat, mime.clone(), write).is_err() {
                        return;
                    }
                    pipes.push((mime, read));
                }
                self.clipboard.io.read(ReadJob {
                    generation,
                    pipes,
                    sender,
                });
            }
            ClipboardEvent::Ready { generation, result } => {
                if generation != self.clipboard.generation {
                    return;
                }
                match result {
                    Ok(item) => self.publish_clipboard(item),
                    Err(error) => {
                        tracing::debug!(%error,"clipboard source keeps ownership; cache incomplete")
                    }
                }
            }
        }
    }
    pub(crate) fn publish_clipboard(&mut self, item: Arc<Item>) {
        let mime_types = item.formats.keys().cloned().collect();
        self.clipboard.item = Some(item.clone());
        set_data_device_selection(
            &self.display_handle,
            &self.seat,
            mime_types,
            Some(Arc::downgrade(&item)),
        );
    }
    pub(crate) fn publish_clipboard_png(&mut self, png: Arc<Vec<u8>>) -> Result<(), String> {
        if png.len() > clipboard_io::MAX_ITEM {
            return Err("clipboard item exceeds 64 MiB".into());
        }
        let mut lease = self.clipboard.io.budget.lease();
        lease.grow(png.len()).map_err(|e| e.to_string())?;
        self.publish_clipboard(Arc::new(Item {
            formats: BTreeMap::from([("image/png".into(), png)]),
            _lease: lease,
        }));
        Ok(())
    }
    pub(crate) fn protect_clipboard(&mut self) {
        self.clipboard.advance();
        self.clipboard.io.cancel_writes();
        // Revoke already bound privileged resources, including old client-owned offers.
        for client in self.clipboard.clients.borrow_mut().drain(..) {
            self.display_handle
                .backend_handle()
                .kill_client(client.id(), DisconnectReason::ConnectionClosed);
        }
    }
}

impl smithay::wayland::selection::ext_data_control::DataControlHandler for LingxiState {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}
impl smithay::wayland::selection::wlr_data_control::DataControlHandler for LingxiState {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        &self.wlr_data_control_state
    }
}
smithay::delegate_ext_data_control!(LingxiState);
smithay::delegate_data_control!(LingxiState);

pub(super) fn trusted(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_some_and(|data| data.trusted_clipboard)
}
