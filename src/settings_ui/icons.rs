// The window's glyphs, as SVG compiled into the exe. GPUI draws an SVG as a
// mask in the element's text colour, so each is a plain 24-unit stroke
// drawing in black: the theme colours it.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

/// A glyph by name, as `svg().path(Icon::Mic.path())` asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Mic,
    Pill,
    Wave,
    Swap,
    Arrow,
    Cursor,
    Sparkle,
    Clock,
    Power,
    Chevron,
    Check,
    Close,
    Plus,
    Search,
    Key,
    Download,
    Copy,
    Refresh,
    Trash,
    Keyboard,
    Alert,
}

impl Icon {
    const ALL: [Icon; 21] = [
        Icon::Mic,
        Icon::Pill,
        Icon::Wave,
        Icon::Swap,
        Icon::Arrow,
        Icon::Cursor,
        Icon::Sparkle,
        Icon::Clock,
        Icon::Power,
        Icon::Chevron,
        Icon::Check,
        Icon::Close,
        Icon::Plus,
        Icon::Search,
        Icon::Key,
        Icon::Download,
        Icon::Copy,
        Icon::Refresh,
        Icon::Trash,
        Icon::Keyboard,
        Icon::Alert,
    ];

    pub fn path(self) -> &'static str {
        match self {
            Icon::Mic => "icons/mic.svg",
            Icon::Pill => "icons/pill.svg",
            Icon::Wave => "icons/wave.svg",
            Icon::Swap => "icons/swap.svg",
            Icon::Arrow => "icons/arrow.svg",
            Icon::Cursor => "icons/cursor.svg",
            Icon::Sparkle => "icons/sparkle.svg",
            Icon::Clock => "icons/clock.svg",
            Icon::Power => "icons/power.svg",
            Icon::Chevron => "icons/chevron.svg",
            Icon::Check => "icons/check.svg",
            Icon::Close => "icons/close.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::Search => "icons/search.svg",
            Icon::Key => "icons/key.svg",
            Icon::Download => "icons/download.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::Refresh => "icons/refresh.svg",
            Icon::Trash => "icons/trash.svg",
            Icon::Keyboard => "icons/keyboard.svg",
            Icon::Alert => "icons/alert.svg",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Icon::Mic => {
                r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M8.5 21h7"/>"#
            }
            Icon::Pill => {
                r#"<rect x="3" y="8" width="18" height="8" rx="4"/><path d="M8 12h.01M12 12h.01M16 12h.01"/>"#
            }
            Icon::Wave => r#"<path d="M3 12h2M7 8v8M11 5v14M15 9v6M19 7v10M21 12h0"/>"#,
            Icon::Swap => r#"<path d="M4 8h13l-3.5-3.5M20 16H7l3.5 3.5"/>"#,
            Icon::Arrow => r#"<path d="M4 12h16M14 6l6 6-6 6"/>"#,
            Icon::Cursor => r#"<path d="M9 4h6M9 20h6M12 4v16M4 12h3M17 12h3"/>"#,
            Icon::Sparkle => {
                r#"<path d="M12 3l1.9 5.6L19.5 10.5l-5.6 1.9L12 18l-1.9-5.6L4.5 10.5l5.6-1.9z"/><path d="M19 17v4M17 19h4"/>"#
            }
            Icon::Clock => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#,
            Icon::Power => r#"<path d="M12 3v8M7.1 6.2a7.5 7.5 0 1 0 9.8 0"/>"#,
            Icon::Chevron => r#"<path d="M6.5 9.5l5.5 5.5 5.5-5.5"/>"#,
            Icon::Check => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
            Icon::Close => r#"<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>"#,
            Icon::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
            Icon::Search => r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>"#,
            Icon::Key => {
                r#"<circle cx="8" cy="15" r="4.5"/><path d="M11.2 11.8L20 3M16.5 6.5l2.5 2.5M14 9l2 2"/>"#
            }
            Icon::Download => r#"<path d="M12 4v11M7.5 10.5L12 15l4.5-4.5M5 20h14"/>"#,
            Icon::Copy => {
                r#"<rect x="8.5" y="8.5" width="11.5" height="11.5" rx="2.5"/><path d="M15.5 8.5V6.5a2.5 2.5 0 0 0-2.5-2.5H6.5A2.5 2.5 0 0 0 4 6.5V13a2.5 2.5 0 0 0 2.5 2.5h2"/>"#
            }
            Icon::Refresh => r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4v4.5H15"/>"#,
            Icon::Trash => {
                r#"<path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l.8 12.5h9.4L17.5 7M10 11v5M14 11v5"/>"#
            }
            Icon::Keyboard => {
                r#"<rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M6 10h.01M9.5 10h.01M13 10h.01M16.5 10h.01M8 14.5h8"/>"#
            }
            Icon::Alert => {
                r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5v5.5M12 16.5h.01"/>"#
            }
        }
    }

    /// 2.25 units is a 1.5px stroke at 16px, the weight of the text beside it.
    fn svg(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
            self.body()
        )
    }
}

/// Hands GPUI the glyphs above by their paths.
pub(super) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|i| i.path() == path)
            .map(|i| Cow::Owned(i.svg().into_bytes())))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .map(|i| i.path())
            .filter(|p| p.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_by_its_own_path_and_parses() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg") && text.ends_with("</svg>"));
        }
        assert_eq!(Assets.list("icons/").unwrap().len(), Icon::ALL.len());
    }
}
