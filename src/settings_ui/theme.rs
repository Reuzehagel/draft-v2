// Every colour the Settings window draws with, and the sizes more than one
// control shares.
//
// Two palettes, picked by the window's appearance — the window follows
// Windows' own light or dark mode, and switches when it does. Panes never
// name a colour: they ask the `Theme` for a role (`surface`, `muted`,
// `accent`), so a new row looks like the rows around it in both modes. The
// accent is the user's (`Config::accent`), laid over either palette.

use crate::config::{parse_hex_color, Accent, Config};
use gpui::{px, rgb, rgba, Hsla, Pixels, WindowAppearance};

#[derive(Clone, Copy, Debug)]
pub(super) struct Theme {
    /// The window behind everything.
    pub bg: Hsla,
    /// The navigation column.
    pub rail: Hsla,
    /// A card.
    pub surface: Hsla,
    /// A control's resting fill: a button, an input, a segment track.
    pub control: Hsla,
    pub control_hover: Hsla,
    /// The selected segment, the knob, the chosen menu row.
    pub raised: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    /// Text and glyphs drawn on `accent`.
    pub on_accent: Hsla,
    /// A tint of the accent, behind the selected navigation item.
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    /// The dimming laid over the window behind a dialog.
    pub scrim: Hsla,
    pub dark: bool,
}

impl Theme {
    pub fn new(appearance: WindowAppearance, cfg: &Config) -> Theme {
        let t = match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme::light(),
        };
        // The text colour: black and white, like the pill.
        let mono = if t.dark { 0xf3f3f5 } else { 0x1a1918 };
        let color = match cfg.accent {
            Accent::Monochrome => None,
            Accent::Windows => windows_accent(t.dark),
            // Mid-edit the field may not be a colour yet; its row says so.
            Accent::Custom => parse_hex_color(&cfg.accent_color),
        };
        t.with_accent(color.unwrap_or(mono))
    }

    fn with_accent(self, hex: u32) -> Theme {
        let c: Hsla = rgb(hex).into();
        // Hover steps away from the background, unless the accent is already
        // at that end of the scale.
        let mut step = if self.dark { 0.07 } else { -0.07 };
        if !(0.0..=1.0).contains(&(c.l + step)) {
            step = -step;
        }
        Theme {
            accent: c,
            accent_hover: Hsla { l: c.l + step, ..c },
            on_accent: on(hex),
            accent_soft: c.opacity(if self.dark { 0.12 } else { 0.10 }),
            ..self
        }
    }

    pub fn dark() -> Theme {
        Theme {
            bg: rgb(0x111113).into(),
            rail: rgb(0x0b0b0c).into(),
            surface: rgb(0x18181b).into(),
            control: rgb(0x222226).into(),
            control_hover: rgb(0x2a2a2f).into(),
            raised: rgb(0x34343a).into(),
            border: rgb(0x26262b).into(),
            border_strong: rgb(0x3a3a41).into(),
            text: rgb(0xf3f3f5).into(),
            muted: rgb(0xa1a1aa).into(),
            faint: rgb(0x6c6c75).into(),
            // The accent roles are `with_accent`'s; these are placeholders.
            accent: rgb(0xf3f3f5).into(),
            accent_hover: rgb(0xf3f3f5).into(),
            on_accent: rgb(0x111113).into(),
            accent_soft: rgb(0xf3f3f5).into(),
            danger: rgb(0xff6b6b).into(),
            success: rgb(0x4ade80).into(),
            scrim: rgba(0x000000a6).into(),
            dark: true,
        }
    }

    pub fn light() -> Theme {
        Theme {
            bg: rgb(0xf6f5f3).into(),
            rail: rgb(0xeeece8).into(),
            surface: rgb(0xffffff).into(),
            control: rgb(0xf1f0ed).into(),
            control_hover: rgb(0xe8e6e2).into(),
            raised: rgb(0xffffff).into(),
            border: rgb(0xe4e2dd).into(),
            border_strong: rgb(0xcfccc5).into(),
            text: rgb(0x1a1918).into(),
            muted: rgb(0x66635e).into(),
            faint: rgb(0x9a968f).into(),
            accent: rgb(0x1a1918).into(),
            accent_hover: rgb(0x1a1918).into(),
            on_accent: rgb(0xffffff).into(),
            accent_soft: rgb(0x1a1918).into(),
            danger: rgb(0xd93636).into(),
            success: rgb(0x1f9d55).into(),
            scrim: rgba(0x1a19185c).into(),
            dark: false,
        }
    }
}

/// The face everything is set in. Segoe UI ships with every Windows Draft
/// runs on; DirectWrite falls back on its own for a glyph it lacks.
pub(super) const FONT: &str = "Segoe UI";
/// Hotkey caps, model ids and keys. Consolas, not Cascadia: it ships with
/// every Windows, where Cascadia only comes with Windows 11.
pub(super) const MONO: &str = "Consolas";

/// The custom accents offered as swatches. The first is the config's default.
pub(super) const ACCENT_PRESETS: [u32; 6] =
    [0xff8a4c, 0xef4444, 0xec4899, 0x8b5cf6, 0x3b82f6, 0x22c55e];

/// A colour the user picked, `0xrrggbb`, to show as itself.
pub(super) fn swatch(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub(super) const WINDOW_W: f32 = 940.0;
pub(super) const WINDOW_H: f32 = 680.0;
pub(super) const WINDOW_MIN_W: f32 = 760.0;
pub(super) const WINDOW_MIN_H: f32 = 520.0;

pub(super) const RAIL_W: Pixels = px(232.0);
/// The widest the pane's column grows: past it, a wide window adds margin,
/// not line length.
pub(super) const CONTENT_MAX_W: Pixels = px(680.0);
/// Height every single-line control shares, so a row of mixed controls lines
/// up: inputs, buttons, menus, segmented choices.
pub(super) const CONTROL_H: Pixels = px(28.0);
pub(super) const RADIUS: Pixels = px(8.0);

// The type scale: every text size is one of these.
/// A pane's title.
pub(super) const TEXT_TITLE: Pixels = px(20.0);
/// A dialog's title.
pub(super) const TEXT_HEADING: Pixels = px(16.0);
/// Row names, controls, inputs, transcripts.
pub(super) const TEXT_BODY: Pixels = px(13.0);
/// Captions, messages, secondary text.
pub(super) const TEXT_CAPTION: Pixels = px(12.0);
/// Card headings, badges, key caps, timestamps.
pub(super) const TEXT_SMALL: Pixels = px(11.0);
pub(super) const CARD_RADIUS: Pixels = px(12.0);

/// Black or white, whichever has the better WCAG contrast on `hex`.
fn on(hex: u32) -> Hsla {
    let lin = |c: u32| {
        let c = (c & 0xff) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * lin(hex >> 16) + 0.7152 * lin(hex >> 8) + 0.0722 * lin(hex);
    // Past this luminance, black has the better contrast.
    if l > 0.179 {
        rgb(0x111113).into()
    } else {
        rgb(0xffffff).into()
    }
}

/// Windows' accent, in the shade its own controls use: Light2 on dark, Dark1
/// on light. `AccentPalette` is eight RGBA entries, lightest first, with the
/// accent itself fourth.
fn windows_accent(dark: bool) -> Option<u32> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
    let mut palette = [0u8; 32];
    let mut size = palette.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent"),
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(palette.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || size < 32 {
        return None;
    }
    let i = if dark { 4 } else { 16 };
    Some(u32::from_be_bytes([
        0,
        palette[i],
        palette[i + 1],
        palette[i + 2],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_the_accent_is_whichever_of_black_and_white_reads() {
        let white: Hsla = rgb(0xffffff).into();
        assert_ne!(on(0xff8a4c), white, "orange takes dark text");
        assert_ne!(on(0xf3f3f5), white);
        assert_eq!(on(0x0063b1), white, "Windows blue takes white");
        assert_eq!(on(0x1a1918), white);
    }
}
