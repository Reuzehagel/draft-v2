# The settings UI runs as a subprocess

The main process owns a winit event loop for the tray, the global hotkeys and the pill. `eframe::run_native` builds its own `EventLoop`, and winit permits only one per process — so the settings window cannot simply open inside the running app. Draft relaunches its own exe with `--settings`; the child owns its event loop, and the main process waits for its exit (on a thread of its own) and reloads `config.toml` afterwards.

## Considered options

- **An egui window in the main process.** Requires driving egui from the existing winit loop by hand, and puts a modal, user-paced UI on the same thread as the hotkey and pill loop — the deadlock this decision exists to avoid.
- **A subprocess with an IPC channel** (pipe, socket, window message). Gives live two-way updates, and adds a protocol, a versioning problem between two builds of the same exe, and a second failure mode when the child dies mid-conversation.
- **A subprocess with config as the only channel.** Chosen.

## Consequences

- **`config.toml` is the entire interface.** The settings window never talks to the main process; it writes config, stashes API keys in the Credential Manager, and exits. Anything the two processes must agree on has to be expressible in the config file.
- **Nothing applies until the window closes.** The main process reloads on child exit, not on save, so there is no live preview of a setting.
- **Reloading is not free.** Hotkey re-registration must release the old bindings before registering the new ones — re-registering an unchanged chord collides with itself.
- **The exe has more than one entry point.** `main` dispatches on `--settings` before the single-instance gate, which is why the settings window can open while the tray app holds the mutex. The `transcribe` subcommand does *not* extend this pattern — it ships as a separate binary for unrelated reasons (see ADR 0001).
- **An unreadable config refuses to open the window** (#93). Because Save writes the whole of `config.toml`, a window opened on defaults would overwrite the real file. A config that *exists but can't be read* (I/O or path error) therefore gets an error dialog naming the file and the cause, and the subprocess exits without opening — rather than a read-only window, which would need every pane to honour a disabled state. A config that fails to *parse* is different: it is backed up to `.toml.bak` first, so opening on defaults is safe — as long as that rename succeeded; a failed backup is only logged today.

## Since

The window moved from eframe/egui to GPUI, which also runs its own platform event loop and so changes none of the above: the subprocess, and `config.toml` as its only channel, stay.

Settings now apply on Save, not on close, which retires the "nothing applies until the window closes" consequence. After a successful Save (and after clearing the history), the window sets a named Windows event, `Local\Draft.SettingsSaved` (`saved_signal.rs`). The main process waits on that event and reloads as it does on exit. The event is a doorbell that carries no data, so `config.toml` and the keyring are still the only channel, and there is no protocol to version. A key-only Save rewrites nothing in `config.toml`, which is why a file watcher wouldn't do.
