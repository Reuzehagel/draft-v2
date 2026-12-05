# The pill

## Looking and measuring

To *look* at the pill without launching anything:

```
cargo test -- --ignored pill::preview
```

writes every mode (over a light and a dark desktop) and every transition (as a filmstrip) to `target/pill-preview/`, through the same `Geom`s and renderer the real window uses. Reach for it whenever you touch `geom.rs` or `render.rs` — it catches what unit tests don't, and has already caught a conceal that left its bar row behind. It cannot show timing, so how a transition *feels* is still a question for the running app. `pill::preview::preview_readme` regenerates the README's `docs/images/pill.png` at 4x; rerun it after a visible change to the pill.

What a frame *costs* is `cargo test --release -- --ignored pill::bench --nocapture`: median time and allocations per animated frame, per mode and scale. Run it before and after any change to `render.rs`, `surface.rs` or `scope.rs`; the commit that last touched this line records the current baseline in its message.

## Rules

Enforced elsewhere: `tests/conventions.rs` (Canvas-only drawing, `write_ex_style`, no `SWP_FRAMECHANGED`, the ladder alone arms a timer), `clippy.toml` (no `set_cursor_hittest`/`set_outer_position`), the module's `#![warn]`s (SAFETY comments) and `a_recording_frame_allocates_nothing`. What's left is judgement:

- A settled pill costs nothing: it asks for no frames. `PillAdapter::wants_frame` is the one gate for frames — no `RedrawRequested → redraw()` path, no per-frame push. `PillWindow::repush` runs only for display topology, DPI, lock/RDP/wake and a home-monitor move — not `WM_DWMCOMPOSITIONCHANGED`.
- Click-through except while showing buttons (the hover bar, or a click-started session's cancel/confirm). Hover is found by *polling* `GetCursorPos` against the window rect (physical pixels); only per-button hover, once expanded, is winit's `CursorMoved`.
- The window is fixed at its envelope and only its pixels animate; `ensure_size` is for DPI changes, not morphs.
- The pill is drawn in the `PILL_BAND_H` band anchored to the envelope's *bottom*, label above. Positions come off `geom::pill_centre_y`, never `pm.height() / 2.0` or the window rect's centre. Button layout lives in `buttons`, every other length in `geom`; `core` is state only.
- An animated frame allocates nothing outside tiny-skia's rasterizer.
- The home monitor (`monitor.rs`) owns the window's rect and scale. The display snapshot refreshes only on display/DPI change, never per poll.
