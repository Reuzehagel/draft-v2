# Draft

Windows push-to-talk speech-to-text: hold a global hotkey, speak, release, and the transcript is pasted at the cursor. Rust, tray-resident. Only `draft-cli` also builds off Windows (`--no-default-features --bin draft-cli`; the app is behind the default `app` feature).

## Commands

No CI: `.githooks/` (turned on at session start) runs fmt, clippy and the convention tests at commit and `cargo test` at push; off Windows the tests don't run, so a PR from there says so. Moving to a new Rust is a PR that bumps `rust-toolchain.toml`.

`#[ignore]`d tests are tools that write files instead of asserting:
- `cargo test -- --ignored tray::tests::preview` draws the tray icon to `target/tray-preview/`.
- `cargo test -- --ignored mark::tests::write` regenerates `assets/draft.ico` after a change to `src/mark.rs`.
- `cargo test --bin draft -- --ignored --nocapture llm::tests::live` sends push-to-command's real request (`DRAFT_COMMAND` sets the instruction) with the stored key.
- `cargo test -- --ignored --nocapture transcribe::live` runs `tests/fixtures/speech.flac` through every keyed Provider and prints transcript, WER and latency: run it before changing a Provider's model or adding a Provider.
- The pill's preview and frame bench are in `src/pill/CLAUDE.md`.

Settings window: `cargo build`, then `Start-Process .\target\debug\draft.exe -ArgumentList '--settings-preview' -Wait`. It draws sample data (safe to publish) and saves every pane to `target/settings-preview/{dark,light,min}/`; rows only some states show are `STATES` in `settings_ui/preview.rs`.

`cargo build`/`cargo test` link `target/debug/draft.exe` and fail with "Access is denied" while a Draft from there runs: stop it first. Launch the exe from PowerShell (from Git Bash it exits 127). The single-instance gate means the user's own running Draft must be closed first. A release build needs the Windows SDK's `fxc.exe` on `PATH` or at `GPUI_FXC_PATH`.

## Branches and PRs

`area/topic` branches, squash-merged. The single commit's message lands as the permanent record. The PR body links the issue with `Closes #N`. Releases: `docs/agents/release.md`. Screenshots in a PR: `docs/agents/issue-tracker.md`.

## Architecture

`lib.rs` is the shared core both binaries use; `main.rs` (`draft.exe`, a window program) is the adapter that performs the Commands the pure cores (`session.rs`, `pill/`) return, and relaunches itself with `--settings` for the GPUI settings window, which talks to the main process only through `config.toml` (ADR 0002). `draft-cli` is a separate console binary (ADR 0001).

## Judgement the checks can't make

- History records every transcript *before* the paste attempt: it is the recovery path for a lost paste.
- The event loop rests at `ControlFlow::Wait`. Anything that reports over a channel must call `wake::Waker::wake` after sending, or the loop won't hear it. A deadline that isn't the pill's goes on a thread that waits on it (`spawn_model_reaper`).
- Settings UI is screenshot-reviewed in light and dark: build rows from `settings_ui/controls.rs` and keep the rail-and-pane structure.
- Name things with `GLOSSARY.md`'s terms; read `docs/adr/` before working in an area one touches. Review rules: `CODING_STANDARDS.md`. Issues live on GitHub (`Reuzehagel/draft-v2`) via `gh`.
