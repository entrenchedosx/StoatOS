//! The dock's pinned applications and how they are stored.
//!
//! The file is plain text, one pin per line: `app <Name>` for a built-in
//! application (its window title name) or `installed <id>` for an installed
//! package. Anything else on a line is ignored, so a damaged or hand-edited
//! file can lose pins but cannot make the dock misbehave, and a file written
//! by a future version that adds line kinds still loads.

use alloc::string::String;
use alloc::vec::Vec;

/// Most pins the dock shows.
pub const MAX_PINS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinRecord {
    /// A built-in application, by its display name (`Files`).
    App(String),
    /// An installed package, by id.
    Installed(String),
}

impl PinRecord {
    pub fn key(&self) -> &str {
        match self {
            Self::App(name) | Self::Installed(name) => name,
        }
    }
}

/// What is pinned before the user changes anything.
pub fn defaults() -> Vec<PinRecord> {
    alloc::vec![PinRecord::App(String::from("Files")), PinRecord::App(String::from("Terminal"))]
}

/// The name a built-in application had before the "Tiger" prefix was dropped,
/// mapped to its current name, so pins saved by an older version still resolve.
fn current_name(name: String) -> String {
    match name.as_str() {
        "Tiger About" => String::from("System Information"),
        "Tiger Installer" => String::from("Install TigerOS"),
        "Tiger Terminal"
        | "Tiger Files"
        | "Tiger Notes"
        | "Tiger Settings"
        | "Tiger Processes"
        | "Tiger Browser"
        | "Tiger Apps"
        | "Tiger Calculator"
        | "Tiger Help"
        | "Tiger Code"
        | "Tiger Security Tools" => String::from(&name["Tiger ".len()..]),
        _ => name,
    }
}

fn clean(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.len() <= 96 && !text.chars().any(char::is_control)).then(|| String::from(text))
}

/// Reads a pin file. Unknown or malformed lines and duplicates are dropped and
/// at most [`MAX_PINS`] pins are kept.
pub fn parse(text: &str) -> Vec<PinRecord> {
    let mut out: Vec<PinRecord> = Vec::new();
    for line in text.lines() {
        let Some((kind, rest)) = line.trim().split_once(' ') else { continue };
        let Some(key) = clean(rest) else { continue };
        let record = match kind {
            "app" => PinRecord::App(current_name(key)),
            "installed" => PinRecord::Installed(key),
            _ => continue,
        };
        if !out.contains(&record) && out.len() < MAX_PINS {
            out.push(record);
        }
    }
    out
}

pub fn serialize(pins: &[PinRecord]) -> String {
    let mut out = String::new();
    for pin in pins {
        out.push_str(match pin {
            PinRecord::App(_) => "app ",
            PinRecord::Installed(_) => "installed ",
        });
        out.push_str(pin.key());
        out.push('\n');
    }
    out
}

/// Pins the record if it is not pinned (and there is room), unpins it if it is.
/// Returns `Some(true)` pinned, `Some(false)` unpinned, `None` when the dock is full.
pub fn toggle(pins: &mut Vec<PinRecord>, record: &PinRecord) -> Option<bool> {
    if let Some(at) = pins.iter().position(|p| p == record) {
        pins.remove(at);
        return Some(false);
    }
    if pins.len() >= MAX_PINS {
        return None;
    }
    pins.push(record.clone());
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_round_trip_in_order() {
        let pins = alloc::vec![
            PinRecord::App(String::from("Notes")),
            PinRecord::Installed(String::from("org.example.hello-tiger")),
            PinRecord::App(String::from("Files")),
        ];
        assert_eq!(parse(&serialize(&pins)), pins);
        assert_eq!(serialize(&[]), "");
    }

    #[test]
    fn damaged_files_lose_pins_but_never_misbehave() {
        let text = "app Files\n\ngarbage\napp\nfuture-kind something\napp Files\ninstalled \ninstalled a.b\n  app   Notes  \nunknown x y\napp \u{7}bad\n";
        assert_eq!(
            parse(text),
            [PinRecord::App(String::from("Files")), PinRecord::Installed(String::from("a.b")), PinRecord::App(String::from("Notes"))]
        );
        assert!(parse("\0\0\0\u{ff}").is_empty());
        let long = alloc::format!("app {}\n", "x".repeat(500));
        assert!(parse(&long).is_empty());
    }

    #[test]
    fn the_dock_holds_a_bounded_number_of_pins() {
        let text: String = (0..20).map(|i| alloc::format!("installed app.n{i}\n")).collect();
        assert_eq!(parse(&text).len(), MAX_PINS);
        let mut pins = parse(&text);
        assert_eq!(toggle(&mut pins, &PinRecord::Installed(String::from("extra.app"))), None, "full dock refuses");
        assert_eq!(toggle(&mut pins, &PinRecord::Installed(String::from("app.n0"))), Some(false));
        assert_eq!(toggle(&mut pins, &PinRecord::Installed(String::from("extra.app"))), Some(true));
        assert!(pins.contains(&PinRecord::Installed(String::from("extra.app"))));
    }

    #[test]
    fn pins_saved_under_the_old_names_still_resolve() {
        let old = "app Tiger Files\napp Tiger About\napp Tiger Terminal\napp Tiger Files\napp Calculator\n";
        assert_eq!(
            parse(old),
            [
                PinRecord::App(String::from("Files")),
                PinRecord::App(String::from("System Information")),
                PinRecord::App(String::from("Terminal")),
                PinRecord::App(String::from("Calculator")),
            ]
        );
    }

    #[test]
    fn defaults_match_the_original_dock() {
        let d = defaults();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].key(), "Files");
        assert_eq!(d[1].key(), "Terminal");
    }
}
