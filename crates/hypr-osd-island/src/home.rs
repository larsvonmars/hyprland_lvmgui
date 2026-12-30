//! The readings the homescreen's greeting and quick tiles are drawn from.
//!
//! The island used to be a player popup with a calendar; it is the desktop's
//! homescreen now, and a homescreen has to say what the machine is doing before
//! it can be useful. Everything here is one reading of a fact the rest of the
//! collection already knows how to read:
//!
//! * the **wireless link** is [`hardware::network`], and whether the radio is on
//!   at all is [`hardware::radio_on`] - two answers, because "off" and "nothing
//!   joined" are different things a tile has to say differently;
//! * the **sink and the microphone** are the same `wpctl` question asked of two
//!   defaults ([`hardware::volume_of`]);
//! * the **battery** is the kernel's power-supply class, as the bar's pill reads
//!   it;
//! * the **power profile** is `energy`'s, the same reading the settings window's
//!   System tab shows, so the tile cannot disagree with the page that sets it.
//!
//! Bluetooth is deliberately *not* read here: `bluetoothctl` is a conversation of
//! four calls and belongs on the asynchronous chain (`core::bluetooth::refresh`),
//! while this is the one-off read the heartbeat can make. The view takes the two
//! answers together.
//!
//! The greeting is the one thing invented here rather than read, and it is
//! invented on purpose: a homescreen says good morning, and the hour is enough
//! to know which one.

use hypr_osd_core::energy;
use hypr_osd_core::hardware::{self, Battery, Network, Volume};

/// The wireless link as a tile has to tell it apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wifi {
    /// There is no wireless card (or no `iw` to ask): the tile has nothing to
    /// say and is not a switch.
    Missing,
    /// The card is there and the radio is switched off.
    Off,
    /// The radio is on and nothing is joined.
    Disconnected,
    Joined {
        ssid: String,
        signal: i32,
    },
}

impl Wifi {
    /// The tile's state line. An SSID is capped here rather than in the CSS
    /// because the tile's width is fixed (see `IslandView::render_home`), and a
    /// 32-byte SSID would otherwise widen the whole card.
    pub fn state(&self) -> String {
        match self {
            Wifi::Missing => "No adapter".to_string(),
            Wifi::Off => "Off".to_string(),
            Wifi::Disconnected => "Disconnected".to_string(),
            Wifi::Joined { ssid, signal } => format!("{} · {signal}%", cap(ssid, 16)),
        }
    }

    /// Whether the tile can be pressed at all. A machine without a card has
    /// nothing to open a network page about.
    pub fn present(&self) -> bool {
        !matches!(self, Wifi::Missing)
    }
}

/// One reading of everything the homescreen shows that is not bluetooth.
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    /// The person the greeting is addressed to, capitalised. Empty when the
    /// environment does not name one, and then the greeting stands alone.
    pub user: String,
    pub battery: Option<Battery>,
    pub volume: Option<Volume>,
    pub microphone: Option<Volume>,
    pub wifi: Wifi,
    /// `powerprofilesctl get`, or `None` on a machine without the daemon.
    pub power: Option<String>,
}

impl Home {
    /// The line beside the avatar: "Good morning, Lars" or, with no user in the
    /// environment, just the greeting.
    pub fn greeting(&self, hour: u32) -> String {
        greeting_line(hour, &self.user)
    }
}

/// Read the machine. `interface` is the bar's `network_interface`, and the two
/// power-supply names are `bar.conf`'s `battery`/`adapter` - the same values, so
/// the bar's own pill and the homescreen never disagree.
pub fn read(interface: &str, battery_name: &str, adapter: &str) -> Home {
    Home {
        user: user(),
        battery: hardware::battery(battery_name, adapter),
        volume: hardware::volume(),
        microphone: hardware::microphone(),
        wifi: wifi(interface),
        power: energy::active_profile(),
    }
}

/// The wireless link, told apart from the radio.
///
/// The order matters: `iw` reports a link whenever one is up, and a card with an
/// interface but no `iw` is [`Wifi::Missing`] rather than "off" - there is
/// nothing to switch, and a button that claimed otherwise would be a lie.
fn wifi(interface: &str) -> Wifi {
    match hardware::network(interface) {
        Err(()) => Wifi::Missing,
        Ok(Some(Network { ssid, signal, .. })) => Wifi::Joined { ssid, signal },
        Ok(None) if !hardware::radio_on() => Wifi::Off,
        Ok(None) => Wifi::Disconnected,
    }
}

/// The name the greeting uses: `$USER`, then `$LOGNAME`, capitalised so it reads
/// as a name rather than as a variable. No user in the environment is an empty
/// string, not a made-up one.
pub fn user() -> String {
    ["USER", "LOGNAME"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.trim().is_empty())
        .map(|value| {
            let mut chars = value.trim().chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .unwrap_or_default()
}

/// Which greeting an hour deserves. The boundaries are the ordinary ones: the
/// morning starts at five (a 3 a.m. "morning" would be a joke) and the evening
/// at five in the afternoon.
pub fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        _ => "Good night",
    }
}

/// [`greeting`] with the name on the end, when there is one.
pub fn greeting_line(hour: u32, user: &str) -> String {
    if user.is_empty() {
        greeting(hour).to_string()
    } else {
        format!("{}, {user}", greeting(hour))
    }
}

/// The profile a click on the power tile moves to: saver → balanced →
/// performance → saver. Unknown values (a profile this collection has never
/// heard of) start the cycle at the quietest one, which is the safe direction.
pub fn next_profile(profile: &str) -> &'static str {
    match profile {
        "power-saver" => "balanced",
        "balanced" => "performance",
        _ => "power-saver",
    }
}

/// A word capped at `chars` characters, with an ellipsis when it was cut. The
/// view caps its labels' *measured* width too; this is the other half, for the
/// text a tooltip still shows in full.
fn cap(text: &str, chars: usize) -> String {
    let mut iter = text.chars();
    let head: String = iter.by_ref().take(chars).collect();
    if iter.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeting_follows_the_hour() {
        assert_eq!(greeting(0), "Good night");
        assert_eq!(greeting(4), "Good night");
        assert_eq!(greeting(5), "Good morning");
        assert_eq!(greeting(11), "Good morning");
        assert_eq!(greeting(12), "Good afternoon");
        assert_eq!(greeting(16), "Good afternoon");
        assert_eq!(greeting(17), "Good evening");
        assert_eq!(greeting(21), "Good evening");
        assert_eq!(greeting(22), "Good night");
        assert_eq!(greeting(23), "Good night");
    }

    #[test]
    fn a_greeting_without_a_name_still_reads_as_one() {
        assert_eq!(greeting_line(9, ""), "Good morning");
        assert_eq!(greeting_line(9, "Lars"), "Good morning, Lars");
    }

    #[test]
    fn the_power_tile_cycles_through_the_three_profiles() {
        assert_eq!(next_profile("power-saver"), "balanced");
        assert_eq!(next_profile("balanced"), "performance");
        assert_eq!(next_profile("performance"), "power-saver");
        // A profile nobody knows has no obvious successor; the quietest is the
        // one that cannot do harm.
        assert_eq!(next_profile("something-new"), "power-saver");
    }

    #[test]
    fn a_long_ssid_is_capped_rather_than_widening_the_tile() {
        let wifi = Wifi::Joined {
            ssid: "a-very-long-network-name".to_string(),
            signal: 66,
        };
        // 16 characters, then the ellipsis, then the signal.
        assert_eq!(wifi.state(), "a-very-long-netw… · 66%");
        assert!(wifi.present());
    }

    #[test]
    fn the_three_radio_states_are_told_apart() {
        assert!(!Wifi::Missing.present());
        assert!(Wifi::Off.present());
        assert!(Wifi::Off.state() == "Off");
        assert!(Wifi::Disconnected.state() == "Disconnected");
        // A machine with no card must not be offered as a switch.
        assert!(Wifi::Missing.state() == "No adapter");
    }
}
