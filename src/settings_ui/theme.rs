// Every colour the Settings window draws with, and the sizes more than one
// control shares.
//
// Two palettes, picked by the window's appearance — the window follows
// Windows' own light or dark mode, and switches when it does. Panes never
// name a colour: they ask the `Theme` for a role (`surface`, `muted`,
// `accent`), so a new row looks like the rows around it in both modes.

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
    pub fn for_appearance(appearance: WindowAppearance) -> Theme {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Theme::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Theme::light(),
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
            accent: rgb(0xff8a4c).into(),
            accent_hover: rgb(0xff9d68).into(),
            on_accent: rgb(0x1c0c03).into(),
            accent_soft: rgba(0xff8a4c1f).into(),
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
            accent: rgb(0xe2601f).into(),
            accent_hover: rgb(0xcc5418).into(),
            on_accent: rgb(0xffffff).into(),
            accent_soft: rgba(0xe2601f1a).into(),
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
pub(super) const CARD_RADIUS: Pixels = px(12.0);
