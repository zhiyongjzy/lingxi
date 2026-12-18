//! Native notification placement, visibility and pointer routing share one layout.
use super::{LingxiState, outputs::OutputId};
use crate::{
    config::notifications::NotificationsConfig,
    input::controls::Mode,
    notifications::{CloseReason, Request, Signal, Store, Urgency, bus},
};
use smithay::{
    backend::input::ButtonState,
    utils::{Logical, Rectangle},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub id: Option<u32>,
    pub action: Option<String>,
}
pub(crate) struct Button {
    pub rect: Rectangle<i32, Logical>,
    pub action: String,
    pub label: String,
}
pub(crate) struct Card {
    pub id: u32,
    pub revision: u64,
    pub output: OutputId,
    pub rect: Rectangle<i32, Logical>,
    pub data: Arc<Request>,
    pub buttons: Vec<Button>,
    pub header_height: i32,
    pub body_height: i32,
}
#[derive(Clone, PartialEq)]
struct OutputSlot {
    id: OutputId,
    rect: Rectangle<i32, Logical>,
    fullscreen: bool,
}
#[derive(PartialEq)]
struct Signature {
    generation: u64,
    config: NotificationsConfig,
    hidden: bool,
    outputs: Vec<OutputSlot>,
}
#[derive(Default)]
pub(crate) struct Notifications {
    pub store: Store,
    pub cards: Vec<Card>,
    pub overflow: Vec<(OutputId, Rectangle<i32, Logical>, usize)>,
    pub bus: Option<bus::BusSender>,
    pub ready: bool,
    pub last_error: Option<String>,
    pub hover: Option<Hit>,
    pub pressed: HashMap<u32, Hit>,
    pub retired_buttons: HashSet<u32>,
    signature: Option<Signature>,
}

fn card_height(data: &Request) -> i32 {
    let header = if data.summary.is_empty() { 24 } else { 68 };
    let body = if data.body.is_empty() { 0 } else { 63 };
    let actions = data.actions.iter().filter(|a| a.key != "default").count();
    24 + header
        + body
        + if actions == 0 {
            0
        } else {
            8 + (actions as i32 + 1) / 2 * 30
        }
}
fn card(
    id: u32,
    revision: u64,
    output: OutputId,
    rect: Rectangle<i32, Logical>,
    data: Arc<Request>,
) -> Card {
    let header = if data.summary.is_empty() { 24 } else { 68 };
    let body = if data.body.is_empty() { 0 } else { 63 };
    let y = rect.loc.y + 12 + header + body + 8;
    let width = (rect.size.w - 36) / 2;
    let buttons = data
        .actions
        .iter()
        .filter(|a| a.key != "default")
        .enumerate()
        .map(|(index, a)| Button {
            rect: Rectangle::new(
                (
                    rect.loc.x + 12 + index as i32 % 2 * (width + 12),
                    y + index as i32 / 2 * 30,
                )
                    .into(),
                (width, 26).into(),
            ),
            action: a.key.clone(),
            label: if a.label.is_empty() {
                a.key.clone()
            } else {
                a.label.clone()
            },
        })
        .collect();
    Card {
        id,
        revision,
        output,
        rect,
        data,
        buttons,
        header_height: header,
        body_height: body,
    }
}

impl LingxiState {
    pub(crate) fn notification_snapshot(&self) -> serde_json::Value {
        let mut value = self.notifications.store.snapshot(Instant::now());
        value["enabled"] = serde_json::json!(self.config.notifications.enabled);
        value["service_ready"] = serde_json::json!(self.notifications.ready);
        value["compositor_pid"] = serde_json::json!(std::process::id());
        value["last_error"] = serde_json::json!(self.notifications.last_error);
        value["visible"]=serde_json::json!(self.notifications.cards.iter().map(|card|serde_json::json!({
            "id":card.id,"output_id":card.output.0,
            "x":card.rect.loc.x,"y":card.rect.loc.y,"width":card.rect.size.w,"height":card.rect.size.h,
            "buttons":card.buttons.iter().map(|button|serde_json::json!({"key":button.action,"label":button.label,
                "x":button.rect.loc.x,"y":button.rect.loc.y,"width":button.rect.size.w,"height":button.rect.size.h})).collect::<Vec<_>>()
        })).collect::<Vec<_>>());
        value
    }

    pub(crate) fn handle_notification_event(&mut self, event: bus::Event) {
        match event {
            bus::Event::Ready => {
                self.notifications.ready = true;
                self.notifications.last_error = None;
            }
            bus::Event::Unavailable(error) => {
                self.notifications.ready = false;
                self.notifications.last_error = Some(error.clone());
                tracing::warn!(%error,"Native notifications unavailable");
            }
            bus::Event::Fonts(text) => {
                self.scene_cache.notifications.borrow_mut().set_text(text);
                self.mark_dirty();
            }
            bus::Event::Image { id, revision, icon } => {
                if self.notifications.store.attach_icon(id, revision, icon) {
                    self.refresh_notifications();
                    self.mark_dirty();
                }
            }
            bus::Event::Request(pending) => {
                if pending.cancelled.load(Ordering::Acquire) {
                    return;
                }
                let limit = self.config.notifications.history_limit;
                let result = match pending.command {
                    bus::Command::Notify(request) => self
                        .notifications
                        .store
                        .insert(
                            request,
                            self.current_output_id(),
                            &self.config.notifications,
                            Instant::now(),
                        )
                        .map(|id| bus::Receipt {
                            id,
                            revision: self.notifications.store.items[&id].revision,
                        }),
                    bus::Command::Close { id } => self
                        .notifications
                        .store
                        .close_from_app(id, limit)
                        .map(|signal| {
                            self.notification_signals(vec![signal]);
                            bus::Receipt { id: 0, revision: 0 }
                        }),
                };
                self.refresh_notifications();
                let _ = pending.reply.send(result);
                self.mark_dirty();
                self.refresh_pointer_focus();
            }
        }
    }

    pub(crate) fn notification_signals(&mut self, signals: Vec<Signal>) {
        if let Some(bus) = &self.notifications.bus {
            for signal in signals {
                if let Err(error) = bus.emit(signal) {
                    self.notifications.ready = false;
                    self.notifications.last_error = Some(error.clone());
                    tracing::warn!(%error,"Notification callback delivery failed");
                    break;
                }
            }
        }
    }

    pub(crate) fn dismiss_notifications(&mut self) -> serde_json::Value {
        let ids = self
            .notifications
            .store
            .items
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let signals = ids
            .into_iter()
            .filter_map(|id| {
                self.notifications.store.close(
                    id,
                    CloseReason::Dismissed,
                    self.config.notifications.history_limit,
                )
            })
            .collect();
        self.notification_signals(signals);
        self.refresh_notifications();
        self.mark_dirty();
        self.refresh_pointer_focus();
        self.notification_snapshot()
    }
    pub(crate) fn toggle_notification_dnd(&mut self) -> serde_json::Value {
        let value = !self.notifications.store.do_not_disturb;
        self.notifications.store.set_dnd(value);
        self.refresh_notifications();
        self.mark_dirty();
        self.refresh_pointer_focus();
        self.notification_snapshot()
    }

    pub(crate) fn refresh_notifications(&mut self) {
        if !self.config.notifications.enabled {
            return;
        }
        let now = Instant::now();
        if self.notifications.store.items.is_empty()
            && self.notifications.cards.is_empty()
            && self.notifications.overflow.is_empty()
        {
            self.notifications
                .store
                .history
                .truncate(self.config.notifications.history_limit);
            if self.notifications.hover.take().is_some() {
                self.notifications.store.set_hovered(None, now);
                self.mark_dirty();
            }
            return;
        }
        let active = self.outputs.active_ids();
        let fallback = self.current_output_id();
        self.notifications.store.migrate_outputs(&active, fallback);
        let signals = self
            .notifications
            .store
            .expire(now, self.config.notifications.history_limit);
        self.notification_signals(signals);
        self.notifications
            .store
            .history
            .truncate(self.config.notifications.history_limit);
        let outputs = active
            .iter()
            .filter_map(|id| {
                let output = self.outputs.output(*id)?;
                let rect = self.space.output_geometry(output)?;
                let fullscreen = self.workspaces[self.active_workspace]
                    .layout(Some(*id))
                    .and_then(|layout| layout.fullscreen.as_ref())
                    .is_some_and(|window| self.is_presented(window));
                Some(OutputSlot {
                    id: *id,
                    rect,
                    fullscreen,
                })
            })
            .collect::<Vec<_>>();
        let signature = Signature {
            generation: self.notifications.store.generation,
            config: self.config.notifications.clone(),
            hidden: self.locked || self.input_paused || self.notifications.store.do_not_disturb,
            outputs,
        };
        if self.notifications.signature.as_ref() != Some(&signature) {
            self.notifications.cards.clear();
            self.notifications.overflow.clear();
            if !signature.hidden {
                let config = &signature.config;
                for slot in &signature.outputs {
                    let width =
                        (config.width as i32).min(slot.rect.size.w - 2 * config.margin as i32);
                    if width < 120 {
                        continue;
                    }
                    let x = slot.rect.loc.x + slot.rect.size.w - config.margin as i32 - width;
                    let mut y = slot.rect.loc.y + config.margin as i32;
                    let bottom = slot.rect.loc.y + slot.rect.size.h - config.margin as i32;
                    let candidates = self
                        .notifications
                        .store
                        .ordered(slot.id)
                        .into_iter()
                        .filter(|item| !slot.fullscreen || item.data.urgency == Urgency::Critical)
                        .collect::<Vec<_>>();
                    let total = candidates.len();
                    let mut shown = 0;
                    for item in candidates {
                        let height = card_height(&item.data);
                        if shown >= config.max_visible
                            || y + height + if shown + 1 < total { 28 } else { 0 } > bottom
                        {
                            break;
                        }
                        self.notifications.cards.push(card(
                            item.id,
                            item.revision,
                            slot.id,
                            Rectangle::new((x, y).into(), (width, height).into()),
                            item.data.clone(),
                        ));
                        shown += 1;
                        y += height + 8;
                    }
                    if total > shown && y + 24 <= bottom {
                        self.notifications.overflow.push((
                            slot.id,
                            Rectangle::new((x, y).into(), (width, 24).into()),
                            total - shown,
                        ));
                    }
                }
            }
            let visible = self
                .notifications
                .cards
                .iter()
                .map(|card| card.id)
                .collect::<Vec<_>>();
            self.notifications.store.mark_presented(&visible, now);
            self.notifications.signature = Some(signature);
            self.mark_dirty();
        }
        let hover = self.notification_hit();
        if self.notifications.hover != hover {
            self.notifications
                .store
                .set_hovered(hover.as_ref().and_then(|hit| hit.id), now);
            self.notifications.hover = hover;
            self.mark_dirty();
        }
    }

    pub(crate) fn notification_hit(&self) -> Option<Hit> {
        if self.locked
            || self.input_paused
            || self.controls.mode != Mode::Normal
            || self.controls.gesture.is_some()
            || self.drag_window.is_some()
            || self
                .seat
                .get_pointer()
                .is_some_and(|pointer| pointer.is_grabbed())
        {
            return None;
        }
        let point = self.pointer_location;
        for card in &self.notifications.cards {
            if !card.rect.to_f64().contains(point) {
                continue;
            }
            let action = card
                .buttons
                .iter()
                .find(|button| button.rect.to_f64().contains(point))
                .map(|button| button.action.clone());
            return Some(Hit {
                id: Some(card.id),
                action,
            });
        }
        if self
            .notifications
            .overflow
            .iter()
            .any(|(_, rect, _)| rect.to_f64().contains(point))
        {
            return Some(Hit {
                id: None,
                action: None,
            });
        }
        None
    }

    pub(crate) fn notification_owns_pointer(&self) -> bool {
        !self.notifications.pressed.is_empty() || self.notification_hit().is_some()
    }

    pub(crate) fn notification_button(&mut self, button: u32, state: ButtonState) -> bool {
        if state == ButtonState::Pressed {
            self.notifications.retired_buttons.remove(&button);
            if let Some(hit) = self.notification_hit() {
                self.notifications.pressed.insert(button, hit);
                return true;
            }
            return false;
        }
        if self.notifications.retired_buttons.remove(&button) {
            return true;
        }
        let Some(pressed) = self.notifications.pressed.remove(&button) else {
            return false;
        };
        if self.notification_hit().as_ref() == Some(&pressed) {
            let Some(id) = pressed.id else {
                self.refresh_notifications();
                self.mark_dirty();
                self.refresh_pointer_focus();
                return true;
            };
            let limit = self.config.notifications.history_limit;
            let signals = if button == 0x111 {
                self.notifications
                    .store
                    .close(id, CloseReason::Dismissed, limit)
                    .into_iter()
                    .collect()
            } else if button == 0x110 {
                let key = pressed.action.or_else(|| {
                    self.notifications
                        .store
                        .items
                        .get(&id)
                        .filter(|item| item.data.actions.iter().any(|a| a.key == "default"))
                        .map(|_| "default".to_owned())
                });
                if let Some(key) = key {
                    let token = self.launch_activation_token();
                    self.notifications.store.invoke(id, &key, token, limit)
                } else {
                    self.notifications
                        .store
                        .close(id, CloseReason::Dismissed, limit)
                        .into_iter()
                        .collect()
                }
            } else {
                Vec::new()
            };
            self.notification_signals(signals);
        }
        self.refresh_notifications();
        self.mark_dirty();
        self.refresh_pointer_focus();
        true
    }
}
