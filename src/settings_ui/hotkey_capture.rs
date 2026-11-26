// A hotkey is set by pressing it. This turns the chord GPUI reports into the
// spec `config.toml` stores ("Ctrl+Shift+Backslash"), spelled the way
// `hotkey::parse` reads it — so what the field records is exactly what the
// main process will register, and the parser stays the one judge of it.

/// The modifiers held with a key, as GPUI reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl From<gpui::Modifiers> for Held {
    fn from(m: gpui::Modifiers) -> Self {
        Held {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            win: m.platform,
        }
    }
}

/// What a key press does to a field that is listening for a chord.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Capture {
    /// This is the new hotkey.
    Chord(String),
    /// Stop listening and keep the old hotkey: Esc on its own.
    Cancel,
    /// A key a hotkey can't use. The field keeps listening.
    Unusable,
    /// A modifier on its own: the chord isn't finished.
    Pending,
}

/// The spec for `key` (GPUI's name for it) held with `held`.
pub(super) fn capture(held: Held, key: &str) -> Capture {
    let any_modifier = held.ctrl || held.alt || held.shift || held.win;
    if matches!(
        key,
        "control" | "ctrl" | "alt" | "shift" | "platform" | "win" | "function"
    ) {
        return Capture::Pending;
    }
    if key == "escape" && !any_modifier {
        return Capture::Cancel;
    }
    let Some(name) = key_name(key) else {
        return Capture::Unusable;
    };
    // GPUI on Windows reports Shift+\ as "|" and clears Shift, so a shifted
    // symbol is itself the Shift.
    let shift = held.shift || SHIFTED.contains(&key);
    let mut parts: Vec<&str> = Vec::new();
    if held.ctrl {
        parts.push("Ctrl");
    }
    if held.alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if held.win {
        parts.push("Win");
    }
    parts.push(&name);
    Capture::Chord(parts.join("+"))
}

/// The characters GPUI reports for a key pressed with Shift (US layout).
const SHIFTED: [&str; 19] = [
    "|", "?", "~", "_", "+", ":", "\"", "<", ">", ")", "!", "@", "#", "$", "%", "^", "&", "*", "(",
];

/// `hotkey::parse`'s name for a key GPUI names `key`; `None` for one it
/// doesn't take.
fn key_name(key: &str) -> Option<String> {
    let named = match key {
        // A shifted symbol is named for its key, whichever GPUI reports.
        "\\" | "|" => "Backslash",
        "/" | "?" => "Slash",
        "`" | "~" => "Backquote",
        "space" => "Space",
        "tab" => "Tab",
        "enter" => "Enter",
        "escape" => "Escape",
        "-" | "_" => "Minus",
        "=" | "+" => "Equal",
        ";" | ":" => "Semicolon",
        "'" | "\"" => "Quote",
        "," | "<" => "Comma",
        "." | ">" => "Period",
        ")" => "0",
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        _ => {
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase().into()),
                _ => {
                    let n: u8 = key.strip_prefix('f')?.parse().ok()?;
                    (1..=12).contains(&n).then(|| format!("F{n}"))
                }
            };
        }
    };
    Some(named.to_string())
}

/// A spec split into the caps a field draws: "Ctrl+Shift+Backslash" is
/// `["Ctrl", "Shift", "\"]`. Symbols read better than their names on a cap.
pub(super) fn caps(spec: &str) -> Vec<String> {
    spec.split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let symbol = match p.to_ascii_lowercase().as_str() {
                "backslash" => "\\",
                "slash" => "/",
                "backquote" | "grave" => "`",
                "minus" => "-",
                "equal" => "=",
                "semicolon" => ";",
                "quote" => "'",
                "comma" => ",",
                "period" => ".",
                "left" => "←",
                "right" => "→",
                "up" => "↑",
                "down" => "↓",
                "control" => "Ctrl",
                "super" | "meta" => "Win",
                _ => return p.to_string(),
            };
            symbol.to_string()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const CTRL: Held = Held {
        ctrl: true,
        alt: false,
        shift: false,
        win: false,
    };

    fn chord(held: Held, key: &str) -> String {
        match capture(held, key) {
            Capture::Chord(s) => s,
            other => panic!("{key}: {other:?}"),
        }
    }

    #[test]
    fn every_default_hotkey_can_be_pressed_back_in() {
        let d = Config::default();
        let alt = Held { alt: true, ..CTRL };
        assert_eq!(chord(CTRL, "\\"), d.hotkey);
        // What Windows sends for Ctrl+Shift+\: the shifted key, Shift cleared.
        assert_eq!(chord(CTRL, "|"), d.command_hotkey);
        assert_eq!(chord(alt, "v"), d.repaste_hotkey);
    }

    #[test]
    fn every_captured_chord_is_one_the_main_process_parses() {
        let keys = [
            "\\", "/", "`", "space", "tab", "enter", "-", "=", ";", "'", ",", ".", "left", "right",
            "up", "down", "a", "z", "0", "9", "f1", "f12",
        ];
        for key in keys {
            let spec = chord(CTRL, key);
            assert!(crate::hotkey::parse(&spec).is_ok(), "{key} -> {spec}");
        }
    }

    #[test]
    fn modifiers_are_written_in_one_order() {
        let all = Held {
            ctrl: true,
            alt: true,
            shift: true,
            win: true,
        };
        assert_eq!(chord(all, "k"), "Ctrl+Alt+Shift+Win+K");
    }

    #[test]
    fn esc_alone_cancels_and_with_a_modifier_is_a_chord() {
        assert_eq!(capture(Held::default(), "escape"), Capture::Cancel);
        assert_eq!(chord(CTRL, "escape"), "Ctrl+Escape");
    }

    #[test]
    fn a_shifted_symbol_is_its_key() {
        let shift = Held {
            shift: true,
            ..CTRL
        };
        assert_eq!(chord(shift, "|"), chord(shift, "\\"));
        assert_eq!(chord(shift, "!"), "Ctrl+Shift+1");
        assert_eq!(chord(CTRL, "!"), "Ctrl+Shift+1");
    }

    #[test]
    fn a_modifier_alone_leaves_the_chord_unfinished() {
        assert_eq!(capture(CTRL, "control"), Capture::Pending);
        assert_eq!(capture(Held::default(), "shift"), Capture::Pending);
    }

    #[test]
    fn a_key_the_parser_lacks_is_unusable() {
        assert_eq!(capture(CTRL, "f13"), Capture::Unusable);
        assert_eq!(capture(CTRL, "pageup"), Capture::Unusable);
        assert_eq!(capture(CTRL, "é"), Capture::Unusable);
    }

    #[test]
    fn caps_show_symbols_for_named_punctuation() {
        assert_eq!(caps("Ctrl+Shift+Backslash"), ["Ctrl", "Shift", "\\"]);
        assert_eq!(caps("ctrl + alt + v"), ["ctrl", "alt", "v"]);
        assert_eq!(caps(""), Vec::<String>::new());
    }
}
