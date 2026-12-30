//! `hypr-osd-notify` - the desktop's notification daemon.
//!
//! This element owns `org.freedesktop.Notifications` on the session bus. Every
//! program that raises a notification (`notify-send`, a browser finishing a
//! download, a chat client) is answered by *this* process, which is what lets the
//! collection replace another daemon's widgetry with its own.
//!
//! It is **headless on purpose** - like `hypr-osd-energy`, it hands [`run`] a
//! widget it never shows. The popup lives in the bar's middle capsule (the
//! notification preview that extends the pill, fades in and out again), and the
//! list lives in the island's centre page. What is here is the part both of them
//! read:
//!
//! * **own the name and answer it.** `Notify` stores a notification, returns an
//!   id and says `Changed`; `CloseNotification` takes one away; the two `Get*`
//!   methods say who this is. The freedesktop signals are emitted from the same
//!   connection, so a sender that watches `NotificationClosed` sees its
//!   notification expire or be dismissed, and one that offers buttons hears
//!   `ActionInvoked`.
//! * **serve the list** on its own interface ([`hypr_osd_core::notify`]): the bar
//!   reads it for the badge and the preview, the island for its centre page, and
//!   both send the buttons' meaning back (`Dismiss`, `DismissAll`, `Invoke`,
//!   `SetDnd`). `Changed` tells them to repaint; there is no polling, and no
//!   second copy of anything.
//! * **remember do-not-disturb** - a key in `~/.config/hypr-osd/notify.conf`,
//!   written when the bar's long press or the centre's switch flips it. It
//!   suppresses previews only: the list keeps filling, so nothing is lost.
//!
//! A preview **fading is not a notification going away**: the bar's capsule
//! extends for a few seconds as a glance, and this store keeps the notification
//! until somebody dismisses it from the centre. That is why there is no expiry
//! timer here at all - the sender's `expire_timeout` is read and deliberately
//! ignored (see [`parse_notify`]).
//!
//! Verbs (`hypr-osd-notify <verb>`) exist for scripting and for testing, and
//! reach the running daemon over D-Bus:
//!
//! ```text
//!   status                          who owns the name, what is waiting
//!   dnd [on|off|toggle]             do-not-disturb (no previews, list untouched)
//!   dismiss <id>  |  clear          take one / every notification away
//!   send <summary> [body]           raise one of our own, for testing
//!   (no verb)                       start the daemon and wait for the bus
//! ```

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use hypr_osd_core::notify::{self, Action, Item, State, URGENCY_CRITICAL, URGENCY_NORMAL};
use hypr_osd_core::{config, css, run, Config, Content, Opts, Osd};

/// Layer-shell namespace, the collection's shared prefix.
const NAMESPACE: &str = "hypr-osd";
/// Element name: `~/.config/hypr-osd/notify.conf`.
const ELEMENT: &str = "notify";

/// How many notifications the list holds before the oldest is forgotten.
const DEFAULT_HISTORY_CAP: i32 = 50;

/// Why a notification went away, as the spec's `NotificationClosed` numbers
/// spell it. 1 is "expired", which this daemon does not use: the *preview*
/// expires, the notification stays.
const REASON_DISMISSED: u32 = 2;
const REASON_CLOSED: u32 = 3;

/// The two interfaces this process publishes. The freedesktop one is the
/// service; the second is the collection's own window onto the same list.
const INTERFACES: &str = r#"
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg name="app_name" type="s" direction="in"/>
      <arg name="replaces_id" type="u" direction="in"/>
      <arg name="app_icon" type="s" direction="in"/>
      <arg name="summary" type="s" direction="in"/>
      <arg name="body" type="s" direction="in"/>
      <arg name="actions" type="as" direction="in"/>
      <arg name="hints" type="a{sv}" direction="in"/>
      <arg name="expire_timeout" type="i" direction="in"/>
      <arg name="id" type="u" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg name="id" type="u" direction="in"/>
    </method>
    <method name="GetCapabilities">
      <arg name="capabilities" type="as" direction="out"/>
    </method>
    <method name="GetServerInformation">
      <arg name="name" type="s" direction="out"/>
      <arg name="vendor" type="s" direction="out"/>
      <arg name="version" type="s" direction="out"/>
      <arg name="spec_version" type="s" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg name="id" type="u"/>
      <arg name="reason" type="u"/>
    </signal>
    <signal name="ActionInvoked">
      <arg name="id" type="u"/>
      <arg name="action_key" type="s"/>
    </signal>
  </interface>
  <interface name="com.schells2.osd.Notify">
    <method name="State">
      <arg name="state" type="s" direction="out"/>
    </method>
    <method name="Dismiss">
      <arg name="id" type="u" direction="in"/>
    </method>
    <method name="DismissAll"/>
    <method name="Invoke">
      <arg name="id" type="u" direction="in"/>
      <arg name="action" type="s" direction="in"/>
    </method>
    <method name="SetDnd">
      <arg name="on" type="b" direction="in"/>
    </method>
    <signal name="Changed"/>
  </interface>
</node>
"#;

/// `~/.config/hypr-osd/notify.conf`, read once at start-up.
struct Settings {
    history_cap: usize,
    config: Config,
}

impl Settings {
    fn load(config: Config) -> Self {
        Settings {
            history_cap: config.i32("history_cap", DEFAULT_HISTORY_CAP).clamp(1, 500) as usize,
            config,
        }
    }
}

/// One `Notify` call, parsed off the bus.
struct Incoming {
    app: String,
    replaces: u32,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: HashMap<String, glib::Variant>,
}

/// The daemon: the list, and the two D-Bus connections it answers on.
struct Daemon {
    settings: Rc<Settings>,
    /// Every notification, newest first - what the preview, the badge and the
    /// centre page all draw.
    items: RefCell<Vec<Item>>,
    dnd: Cell<bool>,
    next_id: Cell<u32>,
    /// The connection that owns `org.freedesktop.Notifications` - where the two
    /// freedesktop signals are emitted from.
    server: RefCell<Option<gio::DBusConnection>>,
    /// The application's own connection - where `Changed` is emitted from, so a
    /// client that talks to our name hears it.
    control: RefCell<Option<gio::DBusConnection>>,
    /// Kept alive for the session: dropping an `OwnerId` gives the name back.
    server_name: RefCell<Option<gio::OwnerId>>,
}

impl Daemon {
    fn new(settings: Rc<Settings>) -> Rc<Daemon> {
        Rc::new(Daemon {
            dnd: Cell::new(settings.config.bool("dnd", false)),
            settings,
            items: RefCell::new(Vec::new()),
            next_id: Cell::new(0),
            server: RefCell::new(None),
            control: RefCell::new(None),
            server_name: RefCell::new(None),
        })
    }

    /// What the bar and the island read: the list, newest first, and DND.
    fn snapshot(&self) -> State {
        State {
            dnd: self.dnd.get(),
            items: self.items.borrow().clone(),
        }
    }

    /// A `Notify` call: store it, announce it, answer with its id.
    fn arrive(&self, incoming: Incoming) -> u32 {
        let urgency = urgency(&incoming.hints);
        let icon = icon_hint(&incoming.app_icon, &incoming.hints);
        let replacing = incoming.replaces != 0
            && self
                .items
                .borrow()
                .iter()
                .any(|item| item.id == incoming.replaces);
        let id = if replacing {
            incoming.replaces
        } else {
            let next = self.next_id.get().wrapping_add(1).max(1);
            self.next_id.set(next);
            next
        };
        let item = Item {
            id,
            app: collapse(&incoming.app),
            summary: collapse(&incoming.summary),
            body: collapse(&incoming.body),
            icon,
            urgency,
            at: notify::now_seconds(),
            actions: action_pairs(&incoming.actions),
        };
        {
            let mut items = self.items.borrow_mut();
            match items.iter_mut().find(|existing| existing.id == id) {
                Some(existing) => *existing = item,
                None => {
                    items.insert(0, item);
                    items.truncate(self.settings.history_cap);
                }
            }
        }
        self.publish();
        id
    }

    /// Take one notification away, and say so on the freedesktop interface.
    fn dismiss(&self, id: u32, reason: u32) {
        let removed = {
            let mut items = self.items.borrow_mut();
            let before = items.len();
            items.retain(|item| item.id != id);
            items.len() != before
        };
        // Closing something that is not there is a no-op, not an error: a sender
        // may also have had its notification replaced.
        if !removed {
            return;
        }
        self.emit_closed(id, reason);
        self.publish();
    }

    fn dismiss_all(&self, reason: u32) {
        let ids: Vec<u32> = self.items.borrow().iter().map(|item| item.id).collect();
        if ids.is_empty() {
            return;
        }
        self.items.borrow_mut().clear();
        for id in ids {
            self.emit_closed(id, reason);
        }
        self.publish();
    }

    /// A button on a row or in the preview: tell the sender, then take it away -
    /// the spec's own rule, and what every other daemon does.
    fn invoke(&self, id: u32, key: &str) {
        if !self.items.borrow().iter().any(|item| item.id == id) {
            return;
        }
        self.emit_action(id, key);
        self.dismiss(id, REASON_DISMISSED);
    }

    fn set_dnd(&self, on: bool) {
        if self.dnd.replace(on) == on {
            return;
        }
        // Written down so a login keeps it; off is a line *removed*, which is the
        // built-in default in this format.
        let _ = config::edit_value(&self.settings.config.path, "dnd", on.then_some("true"));
        self.publish();
    }

    fn emit_closed(&self, id: u32, reason: u32) {
        if let Some(connection) = self.server.borrow().as_ref() {
            let _ = connection.emit_signal(
                None,
                notify::CONTROL_PATH,
                notify::SERVER_NAME,
                "NotificationClosed",
                Some(&(id, reason).to_variant()),
            );
        }
    }

    fn emit_action(&self, id: u32, key: &str) {
        if let Some(connection) = self.server.borrow().as_ref() {
            let _ = connection.emit_signal(
                None,
                notify::CONTROL_PATH,
                notify::SERVER_NAME,
                "ActionInvoked",
                Some(&(id, key.to_string()).to_variant()),
            );
        }
    }

    /// Tell the bar and the island that the list changed.
    fn publish(&self) {
        if let Some(connection) = self.control.borrow().as_ref() {
            let _ = connection.emit_signal(
                None,
                notify::CONTROL_PATH,
                notify::CONTROL_IFACE,
                "Changed",
                None,
            );
        }
    }
}

fn main() -> glib::ExitCode {
    let config = Config::load(ELEMENT);
    let settings = Rc::new(Settings::load(config));

    let opts = Opts {
        app_id: notify::APP_ID.to_string(),
        // Nothing is drawn from this process, so there is no stylesheet of its
        // own: the palette alone is installed, which is what the invisible card
        // uses (see the module comment).
        css: css::stylesheet(""),
        namespace: NAMESPACE.to_string(),
        ..Opts::default()
    };

    let daemon: Rc<OnceCell<Rc<Daemon>>> = Rc::new(OnceCell::new());

    let build = {
        let settings = settings.clone();
        let daemon_cell = daemon.clone();
        Box::new(move |_osd: &Rc<Osd>| {
            let state = Daemon::new(settings.clone());

            // The freedesktop service name, and the connection its signals are
            // emitted from.
            {
                let weak = Rc::downgrade(&state);
                let acquired = move |connection: gio::DBusConnection, _name: &str| {
                    if let Some(daemon) = weak.upgrade() {
                        *daemon.server.borrow_mut() = Some(connection.clone());
                        publish_server(&daemon, &connection);
                    }
                };
                let owned = {
                    let weak = Rc::downgrade(&state);
                    move |_connection: gio::DBusConnection, _name: &str| {
                        if let Some(daemon) = weak.upgrade() {
                            daemon.publish();
                        }
                    }
                };
                let lost = |_connection: Option<gio::DBusConnection>, name: &str| {
                    eprintln!(
                        "hypr-osd-notify: lost {name} - another notification daemon probably \
                         took it (swaync still running?)"
                    );
                };
                let id = gio::bus_own_name(
                    gio::BusType::Session,
                    notify::SERVER_NAME,
                    gio::BusNameOwnerFlags::NONE,
                    acquired,
                    owned,
                    lost,
                );
                *state.server_name.borrow_mut() = Some(id);
            }

            // The collection's own interface, on the application's connection -
            // that is the name (`com.schells2.osd.notify`) the bar and the island
            // call. It can be one loop turn late, because the app registers on
            // `startup` and a build triggered by the very first `activate` can
            // beat that.
            attach_control(&state, 0);

            let _ = daemon_cell.set(state);
            // A widget the shell puts in a card that is never shown: this element
            // is a server, and its business is the bus. (`hypr-osd-energy` is the
            // same shape.)
            Content::Single(gtk::Box::new(gtk::Orientation::Vertical, 0).upcast())
        })
    };

    let handle = {
        let daemon_cell = daemon.clone();
        Rc::new(
            move |_osd: &Rc<Osd>, args: &[String]| -> Result<String, String> {
                let Some(state) = daemon_cell.get().cloned() else {
                    return Err("the notification daemon is not up yet".to_string());
                };
                let verb = args.first().map(String::as_str).unwrap_or("");
                match verb {
                    "" => Ok(String::new()),
                    "status" => Ok(status(&state)),
                    "dnd" => {
                        let mode = args.get(1).map(String::as_str).unwrap_or("toggle");
                        let on = match mode {
                            "on" => true,
                            "off" => false,
                            "toggle" => !state.dnd.get(),
                            other => return Err(format!("`{other}` is not on, off or toggle")),
                        };
                        state.set_dnd(on);
                        Ok(format!(
                            "do-not-disturb {}\n",
                            if on { "on" } else { "off" }
                        ))
                    }
                    "dismiss" => {
                        let id: u32 = args
                            .get(1)
                            .ok_or_else(|| "dismiss wants a notification id".to_string())?
                            .parse()
                            .map_err(|_| "the id is a number (status prints them)".to_string())?;
                        state.dismiss(id, REASON_DISMISSED);
                        Ok(format!("dismissed {id}\n"))
                    }
                    "clear" => {
                        let count = state.items.borrow().len();
                        state.dismiss_all(REASON_DISMISSED);
                        Ok(format!("dismissed {count} notification(s)\n"))
                    }
                    // A notification raised by the daemon itself: the test path that
                    // needs no other program and works even while it does not own
                    // the service name.
                    "send" => {
                        let summary = args
                            .get(1)
                            .cloned()
                            .unwrap_or_else(|| "Test notification".to_string());
                        let body = args.get(2).cloned().unwrap_or_default();
                        let id = state.arrive(Incoming {
                            app: "hypr-osd".to_string(),
                            replaces: 0,
                            app_icon: String::new(),
                            summary,
                            body,
                            actions: Vec::new(),
                            hints: HashMap::new(),
                        });
                        Ok(format!("notification {id}\n"))
                    }
                    other => Err(format!(
                        "unknown command `{other}` (status | dnd [on|off|toggle] | \
                         dismiss <id> | clear | send <summary> [body])"
                    )),
                }
            },
        )
    };

    run(opts, build, handle)
}

/// Publish the freedesktop interface on the connection that owns its name.
///
/// It shares the object path with the collection's own interface (below): one
/// object, two faces, exactly the way the spec leaves room for.
fn publish_server(daemon: &Rc<Daemon>, connection: &gio::DBusConnection) {
    let Ok(node) = gio::DBusNodeInfo::for_xml(INTERFACES) else {
        eprintln!("hypr-osd-notify: the notification interface XML is invalid");
        return;
    };
    let Some(interface) = node.interfaces().first() else {
        return;
    };
    let state = daemon.clone();
    let registered = connection
        .register_object(notify::CONTROL_PATH, interface)
        .method_call(
            move |_connection, _sender, _path, _interface, method, params, invocation| {
                on_server(&state, method, &params, invocation);
            },
        )
        .build();
    if let Err(error) = registered {
        eprintln!(
            "hypr-osd-notify: could not publish {}: {error}",
            notify::CONTROL_PATH
        );
    }
}

/// Attach the collection's own interface to the application's connection.
///
/// `attempt` counts the retries: the first build can run before
/// `GApplication`'s `startup` has given the process a bus connection, and one
/// or two loop turns is enough. A daemon with no connection would be a daemon
/// nobody can read, so the failure is logged rather than swallowed.
fn attach_control(daemon: &Rc<Daemon>, attempt: u8) {
    const RETRIES: u8 = 20;
    let Some(app) = gio::Application::default() else {
        return;
    };
    let Some(connection) = gtk::gio::prelude::ApplicationExt::dbus_connection(&app) else {
        if attempt < RETRIES {
            let weak = Rc::downgrade(daemon);
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(daemon) = weak.upgrade() {
                    attach_control(&daemon, attempt + 1);
                }
            });
        } else {
            eprintln!("hypr-osd-notify: the application never got a session-bus connection");
        }
        return;
    };
    *daemon.control.borrow_mut() = Some(connection.clone());

    let Ok(node) = gio::DBusNodeInfo::for_xml(INTERFACES) else {
        return;
    };
    let Some(interface) = node.interfaces().get(1) else {
        return;
    };
    let state = daemon.clone();
    let registered = connection
        .register_object(notify::CONTROL_PATH, interface)
        .method_call(
            move |_connection, _sender, _path, _interface, method, params, invocation| {
                on_control(&state, method, &params, invocation);
            },
        )
        .build();
    if let Err(error) = registered {
        eprintln!("hypr-osd-notify: could not publish the centre interface: {error}");
    }
}

/// One method call on `org.freedesktop.Notifications`.
fn on_server(
    daemon: &Rc<Daemon>,
    method: &str,
    params: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        "Notify" => match parse_notify(params) {
            Some(incoming) => {
                let id = daemon.arrive(incoming);
                invocation.return_value(Some(&(id,).to_variant()));
            }
            None => {
                invocation.return_dbus_error(
                    notify::SERVER_NAME,
                    "this Notify call does not match the specification",
                );
            }
        },
        "CloseNotification" => {
            let id = params.child_value(0).get::<u32>().unwrap_or(0);
            daemon.dismiss(id, REASON_CLOSED);
            invocation.return_value(None);
        }
        "GetCapabilities" => {
            // Deliberately not `body-markup`: the panels draw plain text, so a
            // sender that sends markup tags gets them shown, not interpreted -
            // saying so up front is the honest answer.
            let capabilities = vec![
                "actions".to_string(),
                "body".to_string(),
                "icon-static".to_string(),
            ];
            invocation.return_value(Some(&(capabilities,).to_variant()));
        }
        "GetServerInformation" => {
            invocation.return_value(Some(
                &(
                    "hypr-osd".to_string(),
                    "hypr-osd".to_string(),
                    env!("CARGO_PKG_VERSION").to_string(),
                    "1.2".to_string(),
                )
                    .to_variant(),
            ));
        }
        other => {
            invocation.return_dbus_error(
                notify::SERVER_NAME,
                &format!("`{other}` is not part of org.freedesktop.Notifications"),
            );
        }
    }
}

/// One method call on `com.schells2.osd.Notify`.
fn on_control(
    daemon: &Rc<Daemon>,
    method: &str,
    params: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        "State" => {
            let state = daemon.snapshot().to_json();
            invocation.return_value(Some(&(state,).to_variant()));
        }
        "Dismiss" => {
            let id = params.child_value(0).get::<u32>().unwrap_or(0);
            daemon.dismiss(id, REASON_DISMISSED);
            invocation.return_value(None);
        }
        "DismissAll" => {
            daemon.dismiss_all(REASON_DISMISSED);
            invocation.return_value(None);
        }
        "Invoke" => {
            let id = params.child_value(0).get::<u32>().unwrap_or(0);
            let action = params
                .child_value(1)
                .get::<String>()
                .unwrap_or_else(|| Action::DEFAULT.to_string());
            daemon.invoke(id, &action);
            invocation.return_value(None);
        }
        "SetDnd" => {
            let on = params.child_value(0).get::<bool>().unwrap_or(false);
            daemon.set_dnd(on);
            invocation.return_value(None);
        }
        other => {
            invocation.return_dbus_error(
                notify::CONTROL_IFACE,
                &format!("`{other}` is not part of {}", notify::CONTROL_IFACE),
            );
        }
    }
}

/// The `Notify` call's eight arguments, as the spec orders them.
///
/// The `expire_timeout` (the last one) is deliberately not read: it is about the
/// sender's *own* popup, and this desktop's preview has a lifetime of its own
/// (`toast_ms` in `bar.conf`). The notification itself stays until it is
/// dismissed, so nothing is lost by ignoring it.
fn parse_notify(params: &glib::Variant) -> Option<Incoming> {
    Some(Incoming {
        app: params.child_value(0).get::<String>()?,
        replaces: params.child_value(1).get::<u32>()?,
        app_icon: params.child_value(2).get::<String>()?,
        summary: params.child_value(3).get::<String>()?,
        body: params.child_value(4).get::<String>()?,
        actions: params
            .child_value(5)
            .get::<Vec<String>>()
            .unwrap_or_default(),
        hints: params
            .child_value(6)
            .get::<HashMap<String, glib::Variant>>()
            .unwrap_or_default(),
    })
}

/// The hint dictionary's best picture, most specific first: the image the
/// sender attached, the application's own icon, the `app_icon` argument, and
/// last the desktop entry to look an icon up with.
///
/// The raw-pixel hints (`image-data`, `icon_data`) are deliberately not read:
/// they are ARGB buffers, and decoding and scaling one here is what the icon
/// theme is for.
fn icon_hint(app_icon: &str, hints: &HashMap<String, glib::Variant>) -> String {
    for name in ["image-path", "image_path", "app-icon"] {
        if let Some(value) = hint(hints, name) {
            return value;
        }
    }
    if !app_icon.is_empty() {
        return app_icon.to_string();
    }
    match hint(hints, "desktop-entry") {
        Some(entry) => entry.strip_suffix(".desktop").unwrap_or(&entry).to_string(),
        None => String::new(),
    }
}

fn hint(hints: &HashMap<String, glib::Variant>, name: &str) -> Option<String> {
    hints
        .get(name)?
        .get::<String>()
        .filter(|value| !value.is_empty())
}

/// The urgency byte, normal when the sender said nothing (or said it in a type
/// the spec does not use).
fn urgency(hints: &HashMap<String, glib::Variant>) -> u8 {
    hints
        .get("urgency")
        .and_then(|value| value.get::<u8>())
        .unwrap_or(URGENCY_NORMAL)
        .min(URGENCY_CRITICAL)
}

/// The flat `["key", "label", …]` list the spec uses, as pairs. A trailing key
/// with no label is dropped rather than drawn as an empty button.
fn action_pairs(actions: &[String]) -> Vec<Action> {
    actions
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|pair| !pair[0].is_empty())
        .map(|pair| Action {
            key: pair[0].clone(),
            label: pair[1].clone(),
        })
        .collect()
}

/// One line out of text that may carry its own breaks: every panel that draws a
/// notification gives it one line, and a newline in a label is not one line.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `hypr-osd-notify status`: what the daemon holds, without drawing anything.
fn status(daemon: &Daemon) -> String {
    let state = daemon.snapshot();
    let mut out = String::new();
    let owner = server_owner(daemon);
    let ours = daemon
        .server
        .borrow()
        .as_ref()
        .and_then(|connection| connection.unique_name())
        .map(|name| name.to_string());
    match owner {
        Some(owner) if Some(&owner) == ours.as_ref() => out.push_str(&format!(
            "server    {name} -> {owner} (this daemon)\n",
            name = notify::SERVER_NAME
        )),
        Some(owner) => out.push_str(&format!(
            "server    {name} -> {owner} (another daemon - swaync still running?)\n",
            name = notify::SERVER_NAME
        )),
        None => out.push_str(&format!(
            "server    {name} is not owned - nothing can deliver notifications\n",
            name = notify::SERVER_NAME
        )),
    }
    out.push_str(&format!(
        "dnd       {}\n",
        if state.dnd { "on" } else { "off" }
    ));
    out.push_str(&format!("waiting   {}\n", state.count()));
    let now = notify::now_seconds();
    for item in state.items.iter().take(10) {
        out.push_str(&format!(
            "  {id:<4} {app} · {title} · {age}\n",
            id = item.id,
            app = if item.app.is_empty() { "?" } else { &item.app },
            title = item.title(),
            age = item.age(now),
        ));
    }
    out
}

/// Who owns the notification service name right now, asked of the bus.
///
/// A daemon that lost the name (another one started afterwards) is invisible in
/// its own state, and the panels would keep showing a list nobody is adding to -
/// so `status` says it out loud instead.
fn server_owner(daemon: &Daemon) -> Option<String> {
    let connection = daemon
        .control
        .borrow()
        .clone()
        .or_else(|| daemon.server.borrow().clone())?;
    let reply = connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(notify::SERVER_NAME,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    reply.child_value(0).get::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `Notify` call's hint dictionary, as `gio` hands it over: `a{sv}`.
    fn hints(pairs: &[(&str, glib::Variant)]) -> HashMap<String, glib::Variant> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn the_icon_is_the_best_hint_the_sender_gave() {
        let all = hints(&[
            ("image-path", "/tmp/art.png".to_variant()),
            ("app-icon", "mail".to_variant()),
            ("desktop-entry", "org.gnome.Maps.desktop".to_variant()),
        ]);
        assert_eq!(icon_hint("firefox", &all), "/tmp/art.png");
        // The `app_icon` argument is next...
        assert_eq!(icon_hint("firefox", &HashMap::new()), "firefox");
        // ...and the desktop entry loses its file name suffix.
        let entry = hints(&[("desktop-entry", "org.gnome.Maps.desktop".to_variant())]);
        assert_eq!(icon_hint("", &entry), "org.gnome.Maps");
        // Nothing at all: the row stands on the application's first letter.
        assert_eq!(icon_hint("", &HashMap::new()), "");
    }

    #[test]
    fn urgency_is_normal_when_the_sender_says_nothing() {
        assert_eq!(urgency(&HashMap::new()), URGENCY_NORMAL);
        let critical = hints(&[("urgency", 2u8.to_variant())]);
        assert_eq!(urgency(&critical), URGENCY_CRITICAL);
        // The spec's byte, clamped: a sender writing 9 is still only critical.
        let over = hints(&[("urgency", 9u8.to_variant())]);
        assert_eq!(urgency(&over), URGENCY_CRITICAL);
    }

    #[test]
    fn the_action_list_is_pairs_and_a_lone_key_is_dropped() {
        let actions: Vec<String> = ["default", "Open", "folder", "Show folder", "lone"]
            .iter()
            .map(|text| text.to_string())
            .collect();
        let pairs = action_pairs(&actions);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].key, "default");
        assert_eq!(pairs[1].label, "Show folder");
        assert!(action_pairs(&[]).is_empty());
    }

    #[test]
    fn text_is_one_line_however_the_sender_wrote_it() {
        assert_eq!(collapse("  a\n long\t title "), "a long title");
    }
}
