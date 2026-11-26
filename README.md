<p align="center">
  <img src="docs/images/logo.png" width="96" alt="Draft icon">
</p>

<h1 align="center">Draft</h1>

<p align="center">
  <b>Push-to-talk speech-to-text for Windows.</b><br>
  Hold a hotkey, speak, release. The transcript lands at your cursor.
</p>

<p align="center">
  <img src="docs/images/pill.png" width="560" alt="The pill overlay: listening, transcribing, pasted">
</p>

<p align="center">
  <a href="#dictating">Dictating</a> ·
  <a href="#transcription-engines">Engines</a> ·
  <a href="#push-to-command">Push-to-command</a> ·
  <a href="#transcribing-a-file">Files</a> ·
  <a href="#building">Building</a>
</p>

---

- **Lives in the tray.** A small pill at the bottom of the screen shows your voice while you talk.
- **Works offline.** The default engine runs on your PC. No API key, no cloud.
- **Or use the cloud.** Mistral, Groq, OpenAI, Reson8 or ElevenLabs, falling back to the local model if they fail.
- **Ask instead of type.** A second hotkey sends your words to a chat model and pastes the *answer*.
- **Never loses a word.** Every transcript is saved before it's pasted.

<p align="center">
  <img src="docs/images/settings-recording.png" width="32%" alt="Settings: Recording pane">
  <img src="docs/images/settings-transcription.png" width="32%" alt="Settings: Transcription pane">
  <img src="docs/images/settings-replacements.png" width="32%" alt="Settings: Replacements pane">
</p>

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

Your own **find/replace rules** run on every transcript, in order, optionally whole-word and case-sensitive.

A **custom vocabulary** nudges cloud providers towards names and jargon they'd otherwise get wrong.

## Transcription engines

| Engine | Runs | Needs |
|---|---|---|
| **Parakeet** (default) | on your PC, offline | a one-time ~700 MB download |
| Mistral, Groq, OpenAI, Reson8, ElevenLabs | in the cloud | an API key |

API keys live in the Windows Credential Manager, never in a file. If a cloud provider errors mid-dictation, Draft can fall back to the local model instead of dropping what you said.

## Push-to-command

Speak an instruction, get the answer pasted. Turn it on under **Settings → Commands** and pick a Chat backend:

| Backend | Key | Models listed |
|---|---|---|
| **Cerebras** | Cerebras key, or `CEREBRAS_API_KEY` | `qwen-3.8-27b`, `gpt-oss-120b` |
| **Groq** | same key as Groq transcription | `openai/gpt-oss-120b` |

- **Default:** Cerebras with `qwen-3.8-27b`, or Groq with `openai/gpt-oss-120b` if a Groq key is the only one stored.
- Listed models keep their reasoning out of the answer, so only the answer is pasted. **Other…** sends any model id as typed, with no such settings.
- If a vendor retires your model, push-to-command fails with an error naming it. Draft never switches models on its own; choose another in Settings.

## Transcribing a file

`draft-cli.exe` ships next to `draft.exe` and transcribes recordings you already have:

```powershell
draft-cli transcribe meeting.mp4 > meeting.txt
```

- **Formats:** mp3, mp4, m4a, wav, flac, alac, up to ten minutes.
- Uses your configured provider and key, and runs fine alongside the tray app.
- Only the transcript goes to stdout; everything else goes to stderr.
- Find/replace rules apply. Spoken commands don't (someone saying "new paragraph" on a recording meant it), and nothing is added to history.

### On Linux

Each release also ships `draft-cli-linux-x86_64`, the same command for Linux (x86-64, glibc 2.38 or newer, such as Ubuntu 24.04). There is no settings window there:

- Choose the provider in `~/.config/Draft/config.toml` (`provider = "mistral"`, for example).
- Give its key in an environment variable named after it: `MISTRAL_API_KEY`, `GROQ_API_KEY`, `OPENAI_API_KEY`, `ELEVENLABS_API_KEY` or `RESON8_API_KEY`.
- Local Parakeet needs its model in `~/.local/share/Draft/models/`. Download it with Draft on Windows and copy the folder over.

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

- **`draft.exe`**: the tray app. First run opens Settings; `--settings` opens them directly.
- **`draft-cli.exe`**: the console command above.

On Linux only the console command builds (it needs `libclang` for `bindgen`):

```sh
cargo build --release --no-default-features --bin draft-cli
```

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
