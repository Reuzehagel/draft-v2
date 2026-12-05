# Draft

Windows push-to-talk speech-to-text: hold a global hotkey, speak, release, and the transcript is pasted at the cursor. Rust, tray-resident, no console window in release builds. The app is Windows-only: `cpal`, `global-hotkey`, and the `windows` crate make it non-portable. Only `draft-cli` also ships for Linux (since v2.3.0).

## Commands

There is no CI. `.githooks/pre-commit` runs `cargo fmt --check` and `cargo clippy -D warnings` on every commit, and `.githooks/pre-push` runs `cargo test` on Windows and checks the branch name; a session turns both on at start (`.claude/settings.json`). Off Windows, clippy lints the `x86_64-pc-windows-gnu` target and the tests don't run, so a PR from there says so. Clippy stays warning-free (dead-code warnings were cleaned up deliberately) and the tree stays rustfmt-clean, so an ordinary change never drags a reformat of files it didn't touch. `rust-toolchain.toml` pins the compiler, so every machine builds and lints with the same one: moving to a new Rust is a PR that bumps it.

`#[ignore]`d tests are tools that write files instead of asserting: `cargo test -- --ignored tray::tests::preview` draws the tray icon at every scale, on both taskbars, to `target/tray-preview/`. `cargo test -- --ignored mark::tests::write` regenerates `assets/draft.ico` (the exe and MSI icon, embedded by `build.rs`) after any change to `src/mark.rs` — a test fails until you do. `cargo test --bin draft -- --ignored --nocapture llm::tests::live` sends push-to-command's real request (`DRAFT_COMMAND` sets the instruction) to the configured Chat backend and model, with the stored key, and prints the answer — no microphone needed. `cargo test -- --ignored --nocapture transcribe::live` runs `tests/fixtures/speech.flac` through every Provider with a stored key, with and without the vocabulary hint, and prints each transcript, word error rate and latency; run it before changing a Provider's model or admitting a new Provider (a keyed Provider that errors, such as on a retired model id, fails it). The pill's preview and frame bench are in `src/pill/CLAUDE.md`.

To look at the settings window, `cargo build` then `Start-Process .\target\debug\draft.exe -ArgumentList '--settings-preview' -Wait` (from the repo root): it opens the real window over sample data (never your config, keys or history, so the PNGs are safe to publish), shows each pane, and saves them to `target/settings-preview/{dark,light,min}/` as `01-recording.png`…, plus the rows only some states show (`12-commands-no-key.png`; the list is `STATES` in `settings_ui/preview.rs`), before closing itself. `min` is dark at the window's minimum size. Nothing is saved.

`cargo clippy` doesn't link `target/debug/draft.exe`; `cargo build` and `cargo test` do (`tests/` is an integration test), so they fail with "Access is denied" while a Draft started from `target\debug` runs: stop it first. `cargo build` before launching. Launch the exe from PowerShell (`Start-Process .\draft.exe`); from Git Bash it exits 127 with no output. The single-instance gate means the user's running Draft must be closed first, or the new process exits at once.

## Branches and PRs

Work goes on an `area/topic` branch (`pill/settled-appearance`), never straight to `main`; a worktree that starts on a generated branch name is renamed (`git branch -m`) before its first commit. PRs merge squash-only, and a single-commit PR lands its commit message as written — write it as the permanent record. PR titles and commit subjects carry no number — the squash merge appends `(#PR)` — and the PR body links the issue with `Closes #N`. Releases: `docs/agents/release.md`. Screenshots in a PR: `docs/agents/issue-tracker.md`.

## Architecture

One library and two binaries. `lib.rs` holds the shared core — `paths`, `config`, `secrets`, `logging`, `history`, `http`, `audio`, `postprocess`, `transcribe`, `decode`, `transcription_run` — and nothing in it may reach back to the adapter (no `session`, `pill`, `tray`, `paste`, `hotkey`, `activation`, `settings_ui`, `llm`, `single_instance`). That closure is what makes a second binary possible; keep it.

- **`draft.exe`** (`main.rs`), a *window* program — no console. Two processes come out of it:
  - **Main process**: single-instance gate, tray icon, global hotkeys, winit event loop. It is the *adapter* — it performs the Commands that `session.rs` returns.
  - **Settings subprocess**: the same exe relaunched with `--settings`, running GPUI (`settings_ui/`). The main process reloads `config.toml` on every Save, which the window announces through a named event that carries no data (`saved_signal.rs`), and again when a waiter thread sees it exit — settings never talk to the main process directly.
- **`draft-cli.exe`** (`cli/main.rs`), a *console* program: `draft-cli transcribe <file>` decodes a media file and prints the transcript. A window program can't print to a terminal or make a shell wait for it, hence the separate artifact — see `docs/adr/0001-console-subcommand-in-a-second-binary.md`. It is the one part that also builds off Windows (checked on Linux; macOS is untested): everything only `draft.exe` needs sits behind the default `app` feature, so `cargo build --release --no-default-features --bin draft-cli` builds it there. Code in `lib.rs` that only the app uses (`audio::capture`) is gated `#[cfg(feature = "app")]`; pre-commit lints that build too. Off Windows the keyring has no backend, so keys come from the environment only.

Dictation flow: `hotkey.rs` (raw chord events) → `activation.rs` (FSM: hold/toggle/double-press-lock) → `session.rs` (pure core: events + `now` in, Commands out) → `audio/` (cpal capture, resample to 16 kHz mono) → worker thread → `transcribe/` → `dictation_run.rs` (`postprocess/`: replacements, then voice commands) → `deliver.rs` (history, then `paste.rs`: clipboard+Ctrl+V or SendInput unicode). `pill/` is a peer core, not downstream of dictation.

Transcription run (`transcription_run.rs`): file → `decode.rs` (symphonia demux/decode, resampled to 16 kHz mono by the *same* `audio::resample`) → `transcribe::build` → **Replacements only**. No voice commands (a recording's speaker isn't addressing Draft) and no history (nothing is pasted, so there's nothing to recover). Both are absences by construction, not flags.

Push-to-command (`llm.rs`, `answer_run.rs`): a second hotkey routes the transcript to the Chat backend (Groq or Cerebras, and a model the user chooses — ADR 0004) as an instruction and pastes the answer; it skips the postprocess pipeline.

## Facts that bite

- Config lives at `%APPDATA%\Draft\config.toml`; data, logs, history, and models under `%LOCALAPPDATA%\Draft\`. API keys are in the Windows Credential Manager via the `keyring` crate (`secrets.rs`), never in config. On Linux, where `draft-cli` has no keyring backend, they come from `<PROVIDER>_API_KEY` env vars, config is `~/.config/Draft/config.toml` and models are in `~/.local/share/Draft/models/`.
- Config writes go through `paths::atomic_write`; corrupt configs are backed up as `.toml.bak`, not overwritten.
- An unrecognised `provider` in `config.toml` loads as local Parakeet (with a warning) rather than failing the parse, so removing a Provider costs nobody their settings.
- History (`history.rs`) records every transcript *before* the paste attempt — it is the recovery path for lost pastes. Keep that order.
- The settings UI is screenshot-reviewed for polish, in both light and dark (it follows Windows' mode). Build a new row from `settings_ui/controls.rs` (cards, rows, `pressable` controls) and take colours from `theme.rs` roles and text sizes from its `TEXT_*` scale, never literals; the header of `settings_ui/mod.rs` says which file holds what. Keep the rail-and-pane structure (`GLOSSARY.md`, Settings window).
- A release build compiles GPUI's shaders with the Windows SDK's `fxc.exe`, found on `PATH` or at `GPUI_FXC_PATH`; a debug build compiles them at run time and needs neither.
- Hotkey re-registration on config reload releases old bindings first (re-registering an unchanged chord collides with itself). See `App::rebind` in `main.rs`.
- The event loop is **event-driven**: `ControlFlow::Wait` is the resting state, and `pill::ladder` is the only thing that may arm a timer. Anything that reports over a channel — hotkeys, the tray menu, a transcription worker, the settings waiter — must call `wake::Waker::wake` after sending, or the loop will not hear it. A deadline that isn't the pill's belongs on a thread that can wait on it (see `spawn_model_reaper`), not in `about_to_wait`.
- Anything under `src/pill/` has its own rules in `src/pill/CLAUDE.md`.

## Agent skills

- **Deciding or naming** anything — a Provider's behaviour, a type, a test, an issue title: `GLOSSARY.md` is the glossary and holds standing decisions (one model per Provider, the provider bar). Read `docs/adr/` before working in an area it touches. Details: `docs/agents/domain.md`.
- **Issues and PRDs** live as GitHub issues (`Reuzehagel/draft-v2`) via `gh`. Conventions: `docs/agents/issue-tracker.md`; labels: `docs/agents/triage-labels.md`.
