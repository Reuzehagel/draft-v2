# Draft

Windows push-to-talk speech-to-text: hold a global hotkey, speak, release, and the transcript is pasted at the cursor. Rust, tray-resident. Only `draft-cli` also builds off Windows.

No CI: `.githooks/` runs fmt, clippy and the convention tests at commit and `cargo test` at push.

Releases: `docs/agents/release.md`. Screenshots in a PR: `docs/agents/issue-tracker.md`.
