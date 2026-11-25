# Draft

**Push-to-talk speech-to-text for Windows.**
Hold a hotkey, speak, release — the transcript lands at your cursor.

```
 hold Ctrl+\  →  speak  →  release  →  text appears in whatever app has focus
```

- 🎙️ **Lives in the tray.** A small pill overlay shows your mic level while you talk.
- 🔒 **Works offline.** The default engine runs on your machine — no API key, no cloud.
- ☁️ **Or use the cloud.** Mistral, Groq, OpenAI, Reson8 or ElevenLabs, with a local fallback if they fail.
- 🧠 **Ask instead of type.** A second hotkey sends your words to a chat model and pastes the *answer*.
- 🛟 **Never loses a word.** Every transcript is saved before it's pasted.

---

## Dictating

| Mode | How |
|---|---|
| Hold | Hold `Ctrl+\`, speak, release |
| Toggle | Press once to start, again to stop |
| Lock (Hold option) | Double-press to keep recording hands-free; press again to stop |

Pasted into the wrong window? Tray menu → **Copy last transcript**.

### Say it, don't type it

| Say | Get |
|---|---|
| "new line" / "new paragraph" | a line or paragraph break |
| "scratch that" | the previous segment deleted |
| "all caps" | the next word UPPERCASED |

Your own **find/replace rules** run too (in order, optionally whole-word and case-sensitive), and a **custom vocabulary** nudges providers that accept a hint (OpenAI, Groq).

## Transcription engines

| Engine | Runs | Needs |
|---|---|---|
| **Parakeet** (default) | on your PC, offline | a one-time ~700 MB download from Settings |
| Mistral · Groq · OpenAI · Reson8 · ElevenLabs | in the cloud | an API key |

API keys live in the Windows Credential Manager, never in a file. If a cloud provider errors mid-dictation, Draft can fall back to the local model instead of dropping what you said.

## Push-to-command

Speak an instruction, get the answer pasted. Turn it on under **Settings → Commands** and pick a Chat backend:

| Backend | Key | Models listed |
|---|---|---|
| **Cerebras** | Cerebras key (Commands pane, or `CEREBRAS_API_KEY`) | `qwen-3.8-27b`, `gpt-oss-120b` |
| **Groq** | the same key as Groq transcription | `openai/gpt-oss-120b` |

- **Default:** Cerebras with `qwen-3.8-27b` — or Groq with `openai/gpt-oss-120b` if a Groq key is the only one stored.
- Listed models keep their reasoning out of the answer, so only the answer is pasted. **Other…** sends any model id as typed, with no such settings.
- If a vendor retires your model, push-to-command fails with an error naming it. Draft never switches models on its own — choose another in Settings.

## Transcribing a file

`draft-cli.exe` ships next to `draft.exe` and transcribes recordings you already have:

```powershell
draft-cli transcribe meeting.mp4 > meeting.txt
```

- **Formats:** mp3, mp4, m4a, wav, flac, alac — up to ten minutes.
- Uses your configured provider and key, and runs fine alongside the tray app.
- Only the transcript goes to stdout; everything else goes to stderr.
- Find/replace rules apply. Spoken commands don't (someone saying "new paragraph" on a recording meant it), and nothing is added to history.

| Exit code | Meaning |
|---|---|
| `0` | success (a file with no speech prints nothing) |
| `1` | file unreadable, or the provider failed |
| `2` | file is over ten minutes |

## Building

```powershell
cargo build --release
```

Windows only. You get two binaries in `target/release/`:

- **`draft.exe`** — the tray app. First run opens Settings; `--settings` opens them directly.
- **`draft-cli.exe`** — the console command above.

An MSI that installs both builds from [`wix/`](wix/).

## Where things live

| What | Where |
|---|---|
| Config | `%APPDATA%\Draft\config.toml` |
| Logs, history, models | `%LOCALAPPDATA%\Draft\` |
| API keys | Windows Credential Manager |
| Last recording | `%TEMP%\draft-last.wav` |

## License

MIT
