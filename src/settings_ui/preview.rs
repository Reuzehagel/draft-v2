// `draft.exe --settings-preview <dir>`: open the settings window over the
// real config, show each pane in rail order, and save each as
// `<dir>/<nn>-<pane>.png`, then close. The pixels are the window's own,
// copied out of it by Windows (`PrintWindow`), so a review of the PNGs is a
// review of the window.
//
// Rows that only appear in some states (a pinned display, a missing key, a
// typed model id) are shot too, as `<nn>-<pane>-<state>.png`: each state is
// set through the form's own methods, and the form is reloaded over the real
// config afterwards. Nothing is ever saved, and the close isn't held by the
// unsaved prompt.

use super::state::{Form, ModelPick};
use super::{open_window, Opened, Pane, Settings};
use crate::config::{Accent, Activation, ChatBackend, Config, MonitorPolicy, Provider};
use crate::llm;
use crate::secrets::KeySlot;
use gpui::{App, Application, AsyncApp, WindowHandle};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// How long a pane is shown before it is captured.
const SETTLE: Duration = Duration::from_millis(450);

#[derive(Clone, Copy)]
struct Shot {
    pane: Pane,
    /// Appended to the file name; empty for the pane as configured.
    state: &'static str,
    set: fn(&mut Form),
}

/// The states worth a look beyond the pane as configured: each shows rows
/// the user's own config may never reach.
const STATES: &[Shot] = &[
    Shot {
        pane: Pane::Recording,
        state: "hold",
        set: |form| form.cfg.activation = Activation::Hold,
    },
    Shot {
        pane: Pane::Recording,
        state: "repaste",
        set: |form| form.cfg.repaste = true,
    },
    Shot {
        pane: Pane::Pill,
        state: "resident",
        set: |form| form.cfg.pill.resident = true,
    },
    Shot {
        pane: Pane::Pill,
        state: "pinned",
        set: |form| form.cfg.pill.monitor = MonitorPolicy::Pinned,
    },
    Shot {
        pane: Pane::Transcription,
        state: "reson8",
        set: |form| form.cfg.provider = Provider::Reson8,
    },
    Shot {
        pane: Pane::Commands,
        state: "no-key",
        set: |form| {
            form.cfg.push_to_command = true;
            form.keys.set(KeySlot::Cerebras, String::new());
            form.choose_backend(ChatBackend::Cerebras);
            let default = llm::default_model(ChatBackend::Cerebras);
            form.choose_model(ModelPick::Listed(default));
        },
    },
    Shot {
        pane: Pane::Commands,
        state: "other",
        set: |form| {
            form.keys.set(KeySlot::Cerebras, "preview".into());
            form.choose_backend(ChatBackend::Cerebras);
            form.choose_model(ModelPick::Other);
        },
    },
    Shot {
        pane: Pane::System,
        state: "windows-accent",
        set: |form| form.cfg.accent = Accent::Windows,
    },
    Shot {
        pane: Pane::System,
        state: "custom-accent",
        set: |form| {
            form.cfg.accent = Accent::Custom;
            form.cfg.accent_color = "#3b82f6".into();
        },
    },
];

/// Every pane as configured, then each state after its pane, in rail
/// order.
fn shots() -> Vec<Shot> {
    Pane::ALL
        .iter()
        .flat_map(|&pane| {
            let plain = Shot {
                pane,
                state: "",
                set: |_| {},
            };
            std::iter::once(plain).chain(STATES.iter().filter(move |s| s.pane == pane).copied())
        })
        .collect()
}

fn file_name(n: usize, shot: &Shot) -> String {
    let pane = shot.pane.label().to_lowercase();
    match shot.state {
        "" => format!("{:02}-{pane}.png", n + 1),
        state => format!("{:02}-{pane}-{state}.png", n + 1),
    }
}

pub fn run(dir: PathBuf) -> anyhow::Result<()> {
    std::fs::create_dir_all(&dir)?;
    let cfg = Config::read()?;
    let failed: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let failed_in = failed.clone();
    Application::new()
        .with_assets(super::icons::Assets)
        .run(move |cx: &mut App| {
            let opened = Opened::now(cfg.clone());
            let handle = match open_window(cx, opened) {
                Ok(h) => h,
                Err(e) => {
                    *failed_in.borrow_mut() = Some(e);
                    cx.quit();
                    return;
                }
            };
            cx.spawn(async move |cx| {
                if let Err(e) = shoot_all(handle, &cfg, &dir, cx).await {
                    *failed_in.borrow_mut() = Some(e);
                }
                cx.update(|cx| cx.quit()).ok();
            })
            .detach();
        });
    match failed.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

async fn shoot_all(
    handle: WindowHandle<Settings>,
    cfg: &Config,
    dir: &Path,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    for (n, shot) in shots().iter().enumerate() {
        handle.update(cx, |settings, _, cx| {
            let mut form = Form::load(cfg.clone());
            (shot.set)(&mut form);
            settings.replace_form(form, cx);
            settings.go_to(shot.pane, cx);
        })?;
        cx.background_executor().timer(SETTLE).await;
        let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
        let image = capture::client_area(hwnd)?;
        image.save(dir.join(file_name(n, shot)))?;
    }
    // Back to the config as loaded, so the window closes with nothing to
    // ask about.
    handle.update(cx, |settings, window, cx| {
        settings.replace_form(Form::load(cfg.clone()), cx);
        window.remove_window();
    })?;
    Ok(())
}

fn hwnd(window: &gpui::Window) -> anyhow::Result<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window)?.as_raw() {
        RawWindowHandle::Win32(h) => Ok(h.hwnd.get()),
        other => anyhow::bail!("not a Win32 window: {other:?}"),
    }
}

mod capture {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    /// `PW_CLIENTONLY | PW_RENDERFULLCONTENT`: the client area, as the
    /// compositor has it — GPUI draws through DirectComposition, which a
    /// plain `PrintWindow` comes back blank for.
    const FLAGS: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(0x1 | 0x2);

    pub fn client_area(hwnd: isize) -> anyhow::Result<image::RgbaImage> {
        let hwnd = HWND(hwnd as *mut _);
        let mut rect = RECT::default();
        unsafe { GetClientRect(hwnd, &mut rect)? };
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        anyhow::ensure!(w > 0 && h > 0, "the window has no client area");

        let mut bgra = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bitmap);
            let printed = PrintWindow(hwnd, mem, FLAGS).as_bool();
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    // Negative: rows top-down, as an image has them.
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let rows = GetDIBits(
                mem,
                bitmap,
                0,
                h as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            anyhow::ensure!(printed, "PrintWindow failed");
            anyhow::ensure!(rows == h, "GetDIBits read {rows} of {h} rows");
        }
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }
        image::RgbaImage::from_raw(w as u32, h as u32, bgra)
            .ok_or_else(|| anyhow::anyhow!("the capture is the wrong size"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pane_is_shot_and_each_state_follows_its_page() {
        let shots = shots();
        for pane in Pane::ALL {
            assert!(shots.iter().any(|s| s.pane == pane && s.state.is_empty()));
        }
        for state in STATES {
            let at = shots.iter().position(|s| s.state == state.state).unwrap();
            let plain = shots
                .iter()
                .position(|s| s.pane == state.pane && s.state.is_empty())
                .unwrap();
            assert!(plain < at, "{} comes before its pane", state.state);
        }
        assert_eq!(file_name(0, &shots[0]), "01-recording.png");
    }
}
