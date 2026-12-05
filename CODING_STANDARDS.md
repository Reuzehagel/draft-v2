# Coding standards

Read at review, not implementation. Every rule here is a judgement call: `cargo fmt --check` and `cargo clippy --all-targets -D warnings` already run in `.githooks/pre-commit`, so anything they enforce is out of scope. `CLAUDE.md`'s "Facts that bite" and `src/pill/CLAUDE.md` are binding too; this file holds what only a reviewer reading the diff can judge.

## Prefactors

A change described as "no behaviour change" preserves everything observable, the log included: each `tracing` line keeps its fields, timings above all (`elapsed_ms` is how latency gets diagnosed from a user's log). A line may be reworded or merged; a field may not quietly drop out.

## Tests

- A test names the source's constant (`llm::QWEN_3_8_27B`), never a retyped literal, so a model retirement or a rename breaks only the tests about it.
- A test drives its module through that module's own seams — the fakes pattern of `pill::adapter`'s `PillPort` and `settings_ui::state`'s `Store`. It asserts what crosses its own seam: the answer run's fake Chat transport may check the endpoint, the key and the fields the run routes. The full shape of a request body belongs to the module that builds it, and is asserted there.
- A test never writes to the user's real files under `%APPDATA%\Draft` or `%LOCALAPPDATA%\Draft`. An `#[ignore]`d tool may read them (`llm::tests::live` reads `config.toml`).
- A test of code that reads a dependency's events (a GPUI keystroke, a cpal callback) feeds it what that dependency sends on Windows, and cites the source line it read that from. GPUI reports Ctrl+Shift+\ as `|` with Shift cleared (`gpui-0.2.2/src/platform/windows/keyboard.rs`); a test that fed Shift with `\` passed while recording was broken.
- A test that holds a value still on purpose (a persisted id, an exit code, a window style) is a **pin**: its name or comment says so and names what breaks if the value moves. Any other test that only compares a constant with its own literal checks nothing and goes.

## Replacing code

A PR that replaces a module or a drawing path deletes the old one in the same PR. Tests and previews that still call the old code are not a reason to keep it: `pub` in the library hides dead code from clippy, so nothing else will ask for it back.

## Settings

A pane changes `settings_ui::state::Form` only through `Form`'s fields and methods. An edit with logic in it (by index, by parsing a buffer) is a `Form` method with a test in `state.rs`, never a second copy of the parsing in the window code: the vocabulary chips once re-split the buffer their own way and removed the wrong term.

A settings row that only some states show (a Provider, a toggle, a missing key) has a `STATES` entry in `settings_ui/preview.rs`, so `--settings-preview` draws it whatever the reviewer's own config is.

## Comments

A comment the diff adds or touches makes only claims true of the merged code: a count, a name, which case runs. Later commits in the same branch are where these go stale.

An ordering invariant ("history before paste, do not reorder") is stated once, at the code that enforces it. Code that moves takes its invariant comment along rather than leaving a copy behind.

## Naming

Types, tests and log messages use `GLOSSARY.md`'s terms. A new concept a diff introduces either matches a glossary entry or comes with one.
