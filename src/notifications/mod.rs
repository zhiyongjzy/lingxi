//! Notification lifecycle. The compositor owns this model; I/O never mutates it.
pub(crate) mod bus;
mod image;
pub(crate) use crate::ui::text;

use crate::{compositor::outputs::OutputId, config::notifications::NotificationsConfig};
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const MAX_NOTIFICATIONS: usize = 64;
pub(crate) const MAX_ACTIONS: usize = 16;
pub(crate) const MAX_TEXT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Urgency {
    Low,
    Normal,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Action {
    pub key: String,
    pub label: String,
}

#[derive(Debug)]
pub(crate) struct Icon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub sender: String,
    pub replaces_id: u32,
    pub app: String,
    pub desktop_entry: Option<String>,
    pub summary: String,
    pub body: String,
    pub actions: Vec<Action>,
    pub icon: Option<Arc<Icon>>,
    pub urgency: Urgency,
    pub expire_timeout: i32,
    pub resident: bool,
    pub transient: bool,
}

#[derive(Debug)]
pub(crate) struct Notification {
    pub id: u32,
    pub data: Arc<Request>,
    pub output: Option<OutputId>,
    pub revision: u64,
    order: u64,
    pub presented: bool,
    timeout: Option<Duration>,
    deadline: Option<Instant>,
    waiting_until: Option<Instant>,
    paused: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[repr(u32)]
pub(crate) enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    AppClosed = 3,
    Unshown = 4,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Closed {
        sender: String,
        id: u32,
        reason: CloseReason,
    },
    Invoked {
        sender: String,
        id: u32,
        key: String,
        token: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct History {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub reason: u32,
}

#[derive(Default)]
pub(crate) struct Store {
    next_id: u32,
    pub generation: u64,
    pub items: HashMap<u32, Notification>,
    pub history: VecDeque<History>,
    pub do_not_disturb: bool,
    hovered: Option<u32>,
}

impl Store {
    pub fn insert(
        &mut self,
        request: Request,
        output: Option<OutputId>,
        config: &NotificationsConfig,
        now: Instant,
    ) -> Result<u32, String> {
        if !config.enabled {
            return Err("Notifications are disabled".into());
        }
        if request.expire_timeout < -1 || request.actions.len() > MAX_ACTIONS {
            return Err("Invalid notification timeout or too many actions".into());
        }
        // IDs are standard replacement handles, not D-Bus connection identities.
        // Short-lived clients such as notify-send reuse IDs across connections.
        let replacement = self
            .items
            .get(&request.replaces_id)
            .map(|old| (old.id, old.output, old.presented));
        if replacement.is_none() && self.items.len() >= MAX_NOTIFICATIONS {
            return Err("Notification queue is full".into());
        }
        let (id, output, presented) = if let Some(old) = replacement {
            old
        } else {
            self.next_id = self
                .next_id
                .checked_add(1)
                .ok_or("Notification IDs exhausted")?;
            (self.next_id, output, false)
        };
        let milliseconds = match request.expire_timeout {
            -1 => match request.urgency {
                Urgency::Low => config.low_timeout_ms,
                Urgency::Normal => config.normal_timeout_ms,
                Urgency::Critical => 0,
            },
            value => value as u64,
        };
        let timeout = (milliseconds != 0).then(|| Duration::from_millis(milliseconds));
        let hovered = self.hovered == Some(id);
        self.generation = self.generation.wrapping_add(1);
        self.items.insert(
            id,
            Notification {
                id,
                data: Arc::new(request),
                output,
                revision: self.generation,
                order: self.generation,
                presented,
                timeout,
                deadline: if presented && !hovered {
                    timeout.and_then(|d| now.checked_add(d))
                } else {
                    None
                },
                // Unshown ordinary notifications have a bounded retention period;
                // they close as unshown, not as a displayed notification timing out.
                waiting_until: if !presented {
                    timeout.and_then(|d| now.checked_add(d))
                } else {
                    None
                },
                paused: if presented && hovered { timeout } else { None },
            },
        );
        Ok(id)
    }

    pub fn mark_presented(&mut self, ids: &[u32], now: Instant) {
        for id in ids {
            if let Some(item) = self.items.get_mut(id).filter(|item| !item.presented) {
                item.presented = true;
                item.waiting_until = None;
                if self.hovered == Some(*id) {
                    item.paused = item.timeout;
                } else {
                    item.deadline = item.timeout.and_then(|d| now.checked_add(d));
                }
            }
        }
    }

    pub fn ordered(&self, output: OutputId) -> Vec<&Notification> {
        let mut items = self
            .items
            .values()
            .filter(|item| item.output == Some(output))
            .collect::<Vec<_>>();
        items.sort_by_key(|item| {
            (
                std::cmp::Reverse(item.data.urgency),
                std::cmp::Reverse(item.order),
            )
        });
        items
    }

    pub fn attach_icon(&mut self, id: u32, revision: u64, icon: Arc<Icon>) -> bool {
        let Some(item) = self
            .items
            .get_mut(&id)
            .filter(|item| item.revision == revision)
        else {
            return false;
        };
        Arc::make_mut(&mut item.data).icon = Some(icon);
        self.generation = self.generation.wrapping_add(1);
        item.revision = self.generation;
        true
    }

    pub fn set_hovered(&mut self, id: Option<u32>, now: Instant) {
        let id = id.filter(|id| self.items.contains_key(id));
        if self.hovered == id {
            return;
        }
        if let Some(old) = self.hovered.and_then(|id| self.items.get_mut(&id)) {
            if let Some(remaining) = old.paused.take() {
                old.deadline = now.checked_add(remaining);
            }
        }
        self.hovered = id;
        if let Some(item) = id
            .and_then(|id| self.items.get_mut(&id))
            .filter(|item| item.presented)
        {
            item.paused = item
                .deadline
                .take()
                .map(|deadline| deadline.saturating_duration_since(now));
        }
    }

    pub fn close(&mut self, id: u32, reason: CloseReason, history_limit: usize) -> Option<Signal> {
        let item = self.items.remove(&id)?;
        if self.hovered == Some(id) {
            self.hovered = None;
        }
        if !item.data.transient && reason != CloseReason::AppClosed && history_limit != 0 {
            self.history.push_front(History {
                id,
                app: item.data.app.clone(),
                summary: item.data.summary.clone(),
                body: item.data.body.clone(),
                reason: reason as u32,
            });
        }
        self.history.truncate(history_limit);
        self.generation = self.generation.wrapping_add(1);
        Some(Signal::Closed {
            sender: item.data.sender.clone(),
            id,
            reason,
        })
    }

    pub fn close_from_app(&mut self, id: u32, history_limit: usize) -> Result<Signal, String> {
        self.close(id, CloseReason::AppClosed, history_limit)
            .ok_or_else(|| "Notification no longer exists".into())
    }

    pub fn invoke(
        &mut self,
        id: u32,
        key: &str,
        token: Option<String>,
        history_limit: usize,
    ) -> Vec<Signal> {
        let Some(item) = self.items.get(&id) else {
            return Vec::new();
        };
        if !item.data.actions.iter().any(|action| action.key == key) {
            return Vec::new();
        }
        let resident = item.data.resident;
        let mut result = vec![Signal::Invoked {
            sender: item.data.sender.clone(),
            id,
            key: key.to_owned(),
            token,
        }];
        if !resident {
            if let Some(signal) = self.close(id, CloseReason::Dismissed, history_limit) {
                result.push(signal);
            }
        }
        result
    }

    pub fn expire(&mut self, now: Instant, history_limit: usize) -> Vec<Signal> {
        let mut due = self
            .items
            .values()
            .filter_map(|item| {
                if item.deadline.is_some_and(|d| d <= now) {
                    Some((item.id, CloseReason::Expired))
                } else if item.waiting_until.is_some_and(|d| d <= now) {
                    Some((item.id, CloseReason::Unshown))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        due.sort_by_key(|(id, _)| *id);
        due.into_iter()
            .filter_map(|(id, reason)| self.close(id, reason, history_limit))
            .collect()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.items
            .values()
            .flat_map(|item| [item.deadline, item.waiting_until])
            .flatten()
            .min()
    }

    pub fn migrate_outputs(&mut self, active: &[OutputId], fallback: Option<OutputId>) -> bool {
        let mut changed = false;
        for item in self.items.values_mut() {
            if item.output.is_none_or(|id| !active.contains(&id)) && item.output != fallback {
                item.output = fallback;
                changed = true;
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
        changed
    }

    pub fn set_dnd(&mut self, value: bool) {
        if self.do_not_disturb != value {
            self.do_not_disturb = value;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn snapshot(&self, now: Instant) -> serde_json::Value {
        let mut active = self.items.values().map(|item| serde_json::json!({
            "id":item.id,"app":item.data.app,"desktop_entry":item.data.desktop_entry,
            "summary":item.data.summary,"body":item.data.body,"urgency":item.data.urgency,
            "output_id":item.output.map(|id|id.0),"presented":item.presented,
            "paused":item.paused.is_some(),
            "expires_in_ms":item.deadline.or(item.waiting_until).map(|d|d.saturating_duration_since(now).as_millis()),
            "actions":item.data.actions.iter().map(|a|serde_json::json!({"key":a.key,"label":a.label})).collect::<Vec<_>>()
        })).collect::<Vec<_>>();
        active.sort_by_key(|item| item["id"].as_u64());
        serde_json::json!({"do_not_disturb":self.do_not_disturb,"active":active,"history":self.history})
    }
}

pub(crate) fn bounded_text(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(limit)
        .collect()
}

pub(crate) fn plain_body(value: &str) -> String {
    // Strip only recognized notification markup. A chat message containing
    // ordinary comparisons such as "a < b > c" must survive normalization.
    let bounded = bounded_text(value, MAX_TEXT);
    let mut result = String::new();
    let mut tail = bounded.as_str();
    while let Some(at) = tail.find('<') {
        result.push_str(&tail[..at]);
        let rest = &tail[at..];
        let Some(end) = rest.find('>') else {
            result.push_str(rest);
            tail = "";
            break;
        };
        let content = &rest[1..end];
        let tag = content.trim_end().trim_start_matches('/');
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if content.chars().next().is_some_and(char::is_whitespace)
            || !matches!(name.as_str(), "b" | "i" | "u" | "a" | "img" | "span" | "br")
        {
            result.push_str(&rest[..=end]);
        } else if name == "br" {
            result.push('\n');
        }
        tail = &rest[end + 1..];
    }
    result.push_str(tail);
    bounded_text(&html_escape::decode_html_entities(&result), MAX_TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(sender: &str) -> Request {
        Request {
            sender: sender.into(),
            replaces_id: 0,
            app: "Test".into(),
            desktop_entry: None,
            summary: "Hello".into(),
            body: "中文与 English".into(),
            actions: vec![Action {
                key: "default".into(),
                label: "Open".into(),
            }],
            icon: None,
            urgency: Urgency::Normal,
            expire_timeout: -1,
            resident: false,
            transient: false,
        }
    }
    #[test]
    fn replacement_keeps_id_and_output_across_short_lived_connections() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let id = store
            .insert(request(":1.1"), Some(OutputId(1)), &config, now)
            .unwrap();
        let mut replacement = request(":1.1");
        replacement.replaces_id = id;
        replacement.summary = "Updated".into();
        assert_eq!(
            store
                .insert(replacement, Some(OutputId(2)), &config, now)
                .unwrap(),
            id
        );
        assert_eq!(store.items[&id].output, Some(OutputId(1)));
        let mut other = request(":1.2");
        other.replaces_id = id;
        assert_eq!(
            store
                .insert(other, Some(OutputId(2)), &config, now)
                .unwrap(),
            id
        );
        assert_eq!(store.items[&id].data.sender, ":1.2");
        assert!(store.close_from_app(id, 20).is_ok());
        assert!(store.close_from_app(id, 20).is_err());
    }
    #[test]
    fn visible_timeout_pauses_and_resumes_with_remaining_time() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let id = store
            .insert(request(":1.1"), Some(OutputId(1)), &config, now)
            .unwrap();
        store.mark_presented(&[id], now);
        store.set_hovered(Some(id), now + Duration::from_secs(2));
        assert!(store.expire(now + Duration::from_secs(20), 20).is_empty());
        store.set_hovered(None, now + Duration::from_secs(20));
        assert!(store.expire(now + Duration::from_secs(23), 20).is_empty());
        assert!(
            matches!(store.expire(now+Duration::from_secs(24),20).as_slice(),[Signal::Closed { id: n, reason: CloseReason::Expired,.. }] if *n==id)
        );
    }
    #[test]
    fn critical_and_explicit_persistent_notifications_survive_timeouts() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let mut critical = request(":1.1");
        critical.urgency = Urgency::Critical;
        let first = store
            .insert(critical, Some(OutputId(1)), &config, now)
            .unwrap();
        let mut explicit = request(":1.1");
        explicit.expire_timeout = 0;
        let second = store
            .insert(explicit, Some(OutputId(1)), &config, now)
            .unwrap();
        store.mark_presented(&[first, second], now);
        assert!(
            store
                .expire(now + Duration::from_secs(86400), 20)
                .is_empty()
        );
        assert!(store.deadline().is_none());
    }
    #[test]
    fn unshown_expiry_and_history_are_bounded_and_do_not_replay_actions() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        for _ in 0..4 {
            store.insert(request(":1.1"), None, &config, now).unwrap();
        }
        let signals = store.expire(now + Duration::from_secs(6), 2);
        assert_eq!(signals.len(), 4);
        assert_eq!(store.history.len(), 2);
        assert!(store.items.is_empty());
        assert!(signals.iter().all(|s| matches!(
            s,
            Signal::Closed {
                reason: CloseReason::Unshown,
                ..
            }
        )));
        assert!(store.invoke(1, "default", None, 20).is_empty());
    }
    #[test]
    fn actions_and_resident_behavior_have_ordered_signals() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let id = store.insert(request(":1.1"), None, &config, now).unwrap();
        assert!(
            matches!(store.invoke(id,"default",Some("token".into()),20).as_slice(),[
            Signal::Invoked { token:Some(t),.. }, Signal::Closed { reason:CloseReason::Dismissed,.. }
        ] if t=="token")
        );
        let mut resident = request(":1.1");
        resident.resident = true;
        let id = store.insert(resident, None, &config, now).unwrap();
        assert_eq!(store.invoke(id, "default", None, 20).len(), 1);
        assert!(store.items.contains_key(&id));
    }
    #[test]
    fn disappearing_output_migrates_existing_notifications_only_when_needed() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let id = store
            .insert(request(":1.1"), Some(OutputId(2)), &config, now)
            .unwrap();
        assert!(!store.migrate_outputs(&[OutputId(1), OutputId(2)], Some(OutputId(1))));
        assert!(store.migrate_outputs(&[OutputId(1)], Some(OutputId(1))));
        assert_eq!(store.items[&id].output, Some(OutputId(1)));
        assert!(store.migrate_outputs(&[], None));
        assert_eq!(store.items[&id].output, None);
    }
    #[test]
    fn queue_limits_and_invalid_timeouts_leave_existing_state_unchanged() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        for _ in 0..MAX_NOTIFICATIONS {
            store.insert(request(":1.1"), None, &config, now).unwrap();
        }
        assert!(store.insert(request(":1.1"), None, &config, now).is_err());
        let mut replacement = request(":1.1");
        replacement.replaces_id = 1;
        assert_eq!(store.insert(replacement, None, &config, now).unwrap(), 1);
        let mut invalid = request(":1.1");
        invalid.expire_timeout = -2;
        assert!(store.insert(invalid, None, &config, now).is_err());
        assert_eq!(store.items.len(), MAX_NOTIFICATIONS);
    }
    #[test]
    fn markup_normalization_preserves_plain_comparisons_and_chinese() {
        assert_eq!(
            plain_body("<b>消息</b><br/>a &lt; b &amp; c"),
            "消息\na < b & c"
        );
        assert_eq!(plain_body("a < b > c"), "a < b > c");
        assert_eq!(plain_body("literal <unfinished"), "literal <unfinished");
        assert_eq!(bounded_text("中文测试", 2), "中文");
    }
    #[test]
    fn asynchronous_icons_do_not_reorder_reset_timeouts_or_overwrite_replacements() {
        let mut store = Store::default();
        let config = NotificationsConfig::default();
        let now = Instant::now();
        let first = store
            .insert(request(":1.1"), Some(OutputId(1)), &config, now)
            .unwrap();
        store.mark_presented(&[first], now);
        let revision = store.items[&first].revision;
        let deadline = store.items[&first].deadline;
        let second = store
            .insert(request(":1.1"), Some(OutputId(1)), &config, now)
            .unwrap();
        let icon = Arc::new(Icon {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        });
        assert!(store.attach_icon(first, revision, icon.clone()));
        assert_eq!(
            store
                .ordered(OutputId(1))
                .iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            vec![second, first]
        );
        assert_eq!(store.items[&first].deadline, deadline);
        let old = store.items[&first].revision;
        let mut update = request(":1.2");
        update.replaces_id = first;
        store
            .insert(update, Some(OutputId(2)), &config, now)
            .unwrap();
        assert!(!store.attach_icon(first, old, icon));
        assert!(store.items[&first].data.icon.is_none());
    }
}
