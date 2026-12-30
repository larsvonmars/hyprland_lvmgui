//! Notifications: the model the daemon keeps, and the client the bar and the
//! island read it through.
//!
//! The collection owns the desktop's notifications now (`hypr-osd-notify`),
//! rather than leaving them to `swaync`. That makes this module the one place
//! the three programs agree on what a notification *is*:
//!
//! * the **daemon** fills a [`State`] from the `Notify` calls it answers and
//!   serves it over its own interface ([`CONTROL_IFACE`]) as JSON;
//! * the **bar** asks for that state on its heartbeat and wears the count in its
//!   middle capsule;
//! * the **island** draws the full centre from it, and sends back what the
//!   buttons mean (`Dismiss`, `DismissAll`, `Invoke`, `SetDnd`).
//!
//! JSON rather than a struct-shaped D-Bus signature on purpose: the shape is
//! read and written by exactly these three programs, both halves live in this
//! file, and a field can be added without teaching `gio` a new variant type. The
//! tests below hold the encoding to its own decoding, so the two cannot drift.
//!
//! Age is sent as the moment a notification *arrived* (`at`, Unix seconds)
//! rather than as an age: a panel that is up for a minute repaints the ages
//! itself ([`Item::age`]), instead of going stale between daemon updates.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use serde_json::{json, Value};

/// The freedesktop service name a notification daemon owns. Applications send
/// `Notify` to it; exactly one process on a session bus can.
pub const SERVER_NAME: &str = "org.freedesktop.Notifications";
/// The daemon's own D-Bus name - its `GtkApplication` id, and therefore what its
/// verbs reach.
pub const APP_ID: &str = "com.schells2.osd.notify";
/// Where the daemon's control interface lives. It shares the freedesktop
/// object's path, which the spec leaves free for exactly this kind of addition.
pub const CONTROL_NAME: &str = "com.schells2.osd.notify";
pub const CONTROL_PATH: &str = "/org/freedesktop/Notifications";
pub const CONTROL_IFACE: &str = "com.schells2.osd.Notify";

/// Urgency levels, as the freedesktop spec's byte spells them. Low ones may be
/// dropped sooner; a critical one is the sender saying "do not let this slide",
/// which is why it is drawn in the warning colour everywhere.
pub const URGENCY_LOW: u8 = 0;
pub const URGENCY_NORMAL: u8 = 1;
pub const URGENCY_CRITICAL: u8 = 2;

/// How long a client waits for the daemon's answer. It is a local socket to a
/// process that is running, so a longer wait only means it stopped listening.
const CALL_TIMEOUT_MS: i32 = 1000;

/// One button a notification carries: the key an `ActionInvoked` quotes, and the
/// word the button shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub key: String,
    pub label: String,
}

impl Action {
    /// The key of the click-the-body action, by the spec's convention.
    pub const DEFAULT: &'static str = "default";

    pub fn is_default(&self) -> bool {
        self.key == Self::DEFAULT
    }
}

/// One notification, as the daemon holds it and the panels draw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The daemon's id - what `Dismiss` and `CloseNotification` quote.
    pub id: u32,
    /// What the sending application calls itself.
    pub app: String,
    /// The first line. A sender that left it empty wrote everything into the
    /// body, and then the body is the line ([`Item::title`]).
    pub summary: String,
    /// What came after the summary. Kept as sent - the row is one line, but the
    /// tooltip and the centre's expanded row can show the rest.
    pub body: String,
    /// The best picture hint the sender gave: an icon name, or the path of a
    /// file when it attached one. Empty when there was none.
    pub icon: String,
    /// [`URGENCY_LOW`], [`URGENCY_NORMAL`] or [`URGENCY_CRITICAL`].
    pub urgency: u8,
    /// When it arrived, in seconds since the Unix epoch.
    pub at: u64,
    /// The buttons the sender offered, in its own order. `default` is the one a
    /// click on the body stands for and is not drawn as a button.
    pub actions: Vec<Action>,
}

impl Item {
    /// The line a row draws: the summary, or the body when the sender left the
    /// summary empty.
    pub fn title(&self) -> &str {
        if self.summary.is_empty() {
            &self.body
        } else {
            &self.summary
        }
    }

    /// What came after the title - empty when the title *is* the whole message.
    pub fn detail(&self) -> &str {
        if self.summary.is_empty() {
            ""
        } else {
            &self.body
        }
    }

    /// What the row's tooltip says: everything the sender wrote.
    pub fn tooltip(&self) -> String {
        if self.detail().is_empty() {
            self.title().to_string()
        } else {
            format!("{}\n{}", self.title(), self.detail())
        }
    }

    /// How long ago this arrived, the shortest way of saying it.
    pub fn age(&self, now: u64) -> String {
        age_text(now.saturating_sub(self.at))
    }

    /// The action a click on the body invokes, if the sender offered one.
    pub fn default_action(&self) -> Option<&str> {
        self.actions
            .iter()
            .find(|action| action.is_default())
            .map(|action| action.key.as_str())
    }

    /// The buttons worth drawing - everything except the body's own `default`.
    pub fn buttons(&self) -> impl Iterator<Item = &Action> {
        self.actions.iter().filter(|action| !action.is_default())
    }

    pub fn is_critical(&self) -> bool {
        self.urgency >= URGENCY_CRITICAL
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "app": self.app,
            "summary": self.summary,
            "body": self.body,
            "icon": self.icon,
            "urgency": self.urgency,
            "at": self.at,
            "actions": self
                .actions
                .iter()
                .map(|action| json!([action.key, action.label]))
                .collect::<Vec<_>>(),
        })
    }

    fn from_json(value: &Value) -> Option<Item> {
        Some(Item {
            id: value.get("id")?.as_u64()? as u32,
            app: value.get("app")?.as_str()?.to_string(),
            summary: value
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            body: value
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            icon: value
                .get("icon")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            urgency: value
                .get("urgency")
                .and_then(Value::as_u64)
                .unwrap_or(URGENCY_NORMAL as u64) as u8,
            at: value.get("at").and_then(Value::as_u64).unwrap_or(0),
            actions: value
                .get("actions")
                .and_then(Value::as_array)
                .map(|pairs| {
                    pairs
                        .iter()
                        .filter_map(|pair| {
                            let pair = pair.as_array()?;
                            Some(Action {
                                key: pair.first()?.as_str()?.to_string(),
                                label: pair.get(1)?.as_str()?.to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// Everything a panel draws: the notifications, newest first, and whether the
/// user asked to be left alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Do-not-disturb is on: new notifications are kept but never shown as a
    /// preview in the bar.
    pub dnd: bool,
    /// Newest first, as the centre lists them.
    pub items: Vec<Item>,
}

impl State {
    /// How many are waiting. The badge in the bar and the count in the island
    /// both read this one number.
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// The newest notification, which is what the bar's badge names on hover.
    pub fn latest(&self) -> Option<&Item> {
        self.items.first()
    }

    pub fn to_json(&self) -> String {
        json!({
            "dnd": self.dnd,
            "items": self.items.iter().map(Item::to_json).collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Option<State> {
        let value: Value = serde_json::from_str(text).ok()?;
        Some(State {
            dnd: value.get("dnd").and_then(Value::as_bool).unwrap_or(false),
            items: value
                .get("items")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Item::from_json).collect())
                .unwrap_or_default(),
        })
    }
}

/// `now`, `5 min`, `2 h`, `3 d` - the steps the notification rows use.
pub fn age_text(seconds: u64) -> String {
    match seconds {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{} min", seconds / 60),
        3600..=86_399 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86_400),
    }
}

/// The current time in seconds since the Unix epoch, which is the unit
/// [`Item::at`] is written in.
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// The client
// ---------------------------------------------------------------------------

/// The daemon's control interface, from the outside.
///
/// The proxy is built asynchronously - the session bus may not be up when an
/// element starts - so every method is safe to call before it exists: a call
/// that cannot be made does nothing, and `state` answers `None`. The `changed`
/// callback fires when the daemon becomes reachable for the first time too,
/// which is what lets an element paint from a cold start without polling.
#[derive(Clone)]
pub struct Client {
    inner: Rc<Inner>,
}

struct Inner {
    proxy: RefCell<Option<gio::DBusProxy>>,
    on_changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    /// Start looking for the daemon. Returns immediately; the proxy arrives on a
    /// later main-loop turn.
    pub fn new() -> Client {
        let client = Client {
            inner: Rc::new(Inner {
                proxy: RefCell::new(None),
                on_changed: RefCell::new(None),
            }),
        };
        let inner = client.inner.clone();
        gio::DBusProxy::for_bus(
            gio::BusType::Session,
            gio::DBusProxyFlags::NONE,
            None,
            CONTROL_NAME,
            CONTROL_PATH,
            CONTROL_IFACE,
            gio::Cancellable::NONE,
            move |result| {
                let Ok(proxy) = result else {
                    // The daemon is not running (yet). An element that wants it
                    // up asks it to start with `hardware::launch`, which is what
                    // its autostart is for.
                    return;
                };
                {
                    let weak = Rc::downgrade(&inner);
                    proxy.connect_local("g-signal", false, move |values| {
                        // A signal closure's values start with the *instance*, so
                        // `g-signal` arrives as (proxy, sender, signal name,
                        // parameters) - the name is the third slot. (`gio`'s own
                        // `connect_g_signal` spells the same three arguments.)
                        let member = values.get(2).and_then(|value| value.get::<&str>().ok());
                        if member != Some("Changed") {
                            return None;
                        }
                        if let Some(inner) = weak.upgrade() {
                            inner.changed();
                        }
                        None
                    });
                }
                {
                    let weak = Rc::downgrade(&inner);
                    proxy.connect_local("notify::g-name-owner", false, move |_| {
                        if let Some(inner) = weak.upgrade() {
                            inner.changed();
                        }
                        None
                    });
                }
                *inner.proxy.borrow_mut() = Some(proxy);
                inner.changed();
            },
        );
        client
    }

    /// Run `callback` whenever the daemon says something changed - an arrival, a
    /// dismissal, do-not-disturb - and once when it becomes reachable.
    pub fn on_changed(&self, callback: impl Fn() + 'static) {
        *self.inner.on_changed.borrow_mut() = Some(Rc::new(callback));
    }

    /// Ask for the whole state. `callback` runs on the main loop with `None` when
    /// the daemon cannot be reached.
    pub fn state(&self, callback: impl FnOnce(Option<State>) + 'static) {
        let Some(proxy) = self.inner.proxy.borrow().clone() else {
            callback(None);
            return;
        };
        proxy.call(
            "State",
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| {
                let state = result
                    .ok()
                    .and_then(|value| value.child_value(0).get::<String>())
                    .and_then(|text| State::from_json(&text));
                callback(state);
            },
        );
    }

    /// Take one notification away everywhere - the bar's preview, the centre, the
    /// badge. It is the same thing a click on the centre's close mark asks for.
    pub fn dismiss(&self, id: u32) {
        self.call("Dismiss", Some(&(id,).to_variant()));
    }

    /// Take them all away.
    pub fn dismiss_all(&self) {
        self.call("DismissAll", None);
    }

    /// Invoke one of a notification's actions, exactly as a window's button
    /// would have.
    pub fn invoke(&self, id: u32, action: &str) {
        self.call("Invoke", Some(&(id, action.to_string()).to_variant()));
    }

    /// Turn do-not-disturb on or off.
    pub fn set_dnd(&self, on: bool) {
        self.call("SetDnd", Some(&(on,).to_variant()));
    }

    fn call(&self, method: &'static str, parameters: Option<&glib::Variant>) {
        let Some(proxy) = self.inner.proxy.borrow().clone() else {
            return;
        };
        proxy.call(
            method,
            parameters,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(error) = result {
                    eprintln!("hypr-osd: the notification daemon refused {method}: {error}");
                }
            },
        );
    }

    /// Whether the daemon has answered at least once - what `status` prints so a
    /// session that never started it is visible.
    pub fn connected(&self) -> bool {
        self.inner.proxy.borrow().is_some()
    }
}

impl Inner {
    fn changed(&self) {
        if let Some(callback) = self.on_changed.borrow().as_ref() {
            callback();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32) -> Item {
        Item {
            id,
            app: "Firefox".to_string(),
            summary: "Download finished".to_string(),
            body: "ubuntu.iso".to_string(),
            icon: "firefox".to_string(),
            urgency: URGENCY_NORMAL,
            at: 1_790_619_394,
            actions: vec![
                Action {
                    key: "default".to_string(),
                    label: "Open".to_string(),
                },
                Action {
                    key: "folder".to_string(),
                    label: "Show folder".to_string(),
                },
            ],
        }
    }

    #[test]
    fn a_state_survives_the_round_trip() {
        let state = State {
            dnd: true,
            items: vec![item(3), item(2)],
        };
        assert_eq!(State::from_json(&state.to_json()), Some(state));
    }

    #[test]
    fn a_broken_state_is_no_state() {
        assert_eq!(State::from_json("not json"), None);
        // An item without an id is not a notification: the close button needs one.
        assert_eq!(
            State::from_json(r#"{"items":[{"app":"x"},{"id":1,"app":"y"}]}"#),
            Some(State {
                dnd: false,
                items: vec![Item {
                    id: 1,
                    app: "y".to_string(),
                    summary: String::new(),
                    body: String::new(),
                    icon: String::new(),
                    urgency: URGENCY_NORMAL,
                    at: 0,
                    actions: Vec::new(),
                }],
            })
        );
    }

    #[test]
    fn the_body_is_the_title_when_the_summary_is_empty() {
        let mut notification = item(1);
        notification.summary.clear();
        assert_eq!(notification.title(), "ubuntu.iso");
        assert!(notification.detail().is_empty());
        assert_eq!(notification.tooltip(), "ubuntu.iso");
    }

    #[test]
    fn the_default_action_is_not_a_button() {
        let notification = item(1);
        assert_eq!(notification.default_action(), Some("default"));
        let buttons: Vec<&str> = notification
            .buttons()
            .map(|action| action.key.as_str())
            .collect();
        assert_eq!(buttons, vec!["folder"]);
    }

    #[test]
    fn an_age_reads_the_way_the_panels_say_it() {
        assert_eq!(age_text(0), "now");
        assert_eq!(age_text(59), "now");
        assert_eq!(age_text(60), "1 min");
        assert_eq!(age_text(3599), "59 min");
        assert_eq!(age_text(3600), "1 h");
        assert_eq!(age_text(86_400), "1 d");
        // The clock going backwards (a resume, a time change) is `now`, never a
        // negative age.
        assert_eq!(item(1).age(1), "now");
    }

    #[test]
    fn the_newest_item_is_the_one_the_badge_names() {
        let state = State {
            dnd: false,
            items: vec![item(9), item(8)],
        };
        assert_eq!(state.count(), 2);
        assert_eq!(state.latest().map(|item| item.id), Some(9));
        assert_eq!(State::default().latest(), None);
    }
}
