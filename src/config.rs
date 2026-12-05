use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: String,
    pub activation: Activation,
    /// A name this build doesn't know loads as local Parakeet — see
    /// `provider_or_local`.
    #[serde(deserialize_with = "provider_or_local")]
    pub provider: Provider,
    pub append_trailing_space: bool,
    pub restore_clipboard: bool,
    pub double_press_lock: bool,
    pub paste_mode: PasteMode,
    /// Name of the input device to record from. `None` (the default) means the
    /// system default device, resolved fresh at each session start.
    pub input_device: Option<String>,
    /// **Pre-roll**: keep the microphone open while idle, so a Session starts
    /// with the moment before the hotkey. Off by default — Windows shows the
    /// mic as in use the whole time.
    pub pre_roll: bool,
    /// Ordered find/replace rules applied to every transcript before paste.
    /// Provider-agnostic and instant — the first stage of the post-processing
    /// pipeline (see `src/postprocess`). Empty by default.
    pub replacements: Vec<Replacement>,
    /// Parse spoken formatting commands ("new line", "new paragraph",
    /// "scratch that", "all caps") out of the transcript before paste.
    pub voice_commands: bool,
    /// Custom vocabulary: proper nouns and jargon the recognizer should bias
    /// toward, most important first. Kept as written — `transcribe::vocabulary`
    /// normalises and caps what a Provider is sent, never this list. Local
    /// Parakeet ignores it; use a replacement rule there instead.
    pub vocabulary: Vec<String>,
    /// When the cloud provider errors out (network down, timeout, 5xx),
    /// transcribe locally with Parakeet instead of losing the dictation.
    /// Only takes effect when the local model is downloaded.
    pub fallback_to_local: bool,
    /// Ask the Provider to drop filler words ("um", "uh"). Off sends the
    /// words as said. Only Reson8 offers the switch; the others ignore it.
    pub remove_fillers: bool,
    /// Push-to-command: a second hotkey where speech is an instruction and
    /// the Chat backend's answer is pasted instead of the words.
    pub push_to_command: bool,
    /// The hotkey that triggers push-to-command. Same syntax as `hotkey`.
    pub command_hotkey: String,
    /// Repaste: a hotkey that pastes the newest history entry again.
    pub repaste: bool,
    /// The hotkey that triggers Repaste. Same syntax as `hotkey`.
    pub repaste_hotkey: String,
    /// The **Chat backend** the user chose. `None` until they choose one:
    /// Draft then picks by which keys are stored, every time it asks, so a key
    /// added later can still change the answer. A name this build doesn't
    /// know loads as `None` — see `chat_backend_or_default`.
    #[serde(deserialize_with = "chat_backend_or_default")]
    pub chat_backend: Option<ChatBackend>,
    /// The model on `chat_backend`, sent as written. Read only alongside a
    /// chosen backend; `None` there means that backend's default model.
    pub chat_model: Option<String>,
    /// The colour the Settings window picks out selections and switches with.
    /// Only the Settings window reads it.
    pub accent: Accent,
    /// The colour `Accent::Custom` draws with, as `#rrggbb`. Kept while
    /// another accent is chosen, so switching back finds it.
    pub accent_color: String,
    /// The overlay's own settings.
    pub pill: PillConfig,
}

/// The pill's settings. Its own table (`[pill]`) rather than flat keys, so the
/// residency toggle joins the home-monitor policy and the rest of the overlay's
/// settings as they land, instead of scattering `pill_*` keys across the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PillConfig {
    /// Keep the pill on screen with nothing happening — a nub that says Draft
    /// is on and armed. Off restores the session-only pill: nothing on screen
    /// between dictations, and no idle work at all.
    pub resident: bool,
    /// Which monitor the pill lives on. Governs the session-only pill too —
    /// two behaviours would mean two code paths and a mode-dependent surprise.
    pub monitor: MonitorPolicy,
    /// The monitor `MonitorPolicy::Pinned` names: `QueryDisplayConfig`'s
    /// EDID-derived `monitorDevicePath`, and explicitly **not** `\\.\DISPLAY1`
    /// — a GDI adapter slot is reassigned on replug or reorder, so a pinned
    /// slot is a setting that silently rots. A path that no longer resolves
    /// falls back to the primary monitor.
    pub monitor_pinned_path: Option<String>,
    /// What the expanded pill's body looks like. Islands is the design;
    /// unified is the reduced option, kept because it is nearly free.
    pub body_style: PillBodyStyle,
}

impl Default for PillConfig {
    fn default() -> Self {
        Self {
            resident: true,
            monitor: MonitorPolicy::Focused,
            monitor_pinned_path: None,
            body_style: PillBodyStyle::Islands,
        }
    }
}

/// How the expanded pill draws its button bar.
///
/// A setting rather than a decision because neither state can be misconfigured
/// — unlike the button *set*, which has invariants a user could break. Named
/// states rather than a `unified = true` flag: the file says which body is in
/// force, and "islands" is a thing with a name.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PillBodyStyle {
    /// Three separate shapes with the desktop showing between them.
    #[default]
    Islands,
    /// One body with three uniform slots.
    Unified,
}

/// How the pill's home monitor is derived.
///
/// `Focused` is the default because Draft pastes into the foreground window:
/// the pill is feedback about text that is going to land *there*, so a pill on
/// another monitor is feedback in the wrong place.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MonitorPolicy {
    /// The monitor holding the foreground window.
    Focused,
    /// The monitor holding the cursor, once it has settled there.
    Cursor,
    /// The primary monitor — which is also where every other policy falls back
    /// to when it can't name one.
    Primary,
    /// The monitor named by `monitor_pinned_path`.
    Pinned,
}

impl MonitorPolicy {
    /// Picker order, which is also the order they get more specific in: follow
    /// me, follow my mouse, always here, always *that* one.
    pub const ALL: [MonitorPolicy; 4] = [
        MonitorPolicy::Focused,
        MonitorPolicy::Cursor,
        MonitorPolicy::Primary,
        MonitorPolicy::Pinned,
    ];

    /// Human-readable name, shared by the settings picker and anything else
    /// that has to say which policy is in force.
    pub fn label(self) -> &'static str {
        match self {
            MonitorPolicy::Focused => "Focused window",
            MonitorPolicy::Cursor => "Mouse cursor",
            MonitorPolicy::Primary => "Primary display",
            MonitorPolicy::Pinned => "A specific display",
        }
    }
}

/// A single find/replace rule. Rules run in order, each over the output of
/// the previous one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    /// Text to look for. Empty `from` rules are skipped.
    pub from: String,
    /// What to substitute in. May be empty (deletes the match).
    pub to: String,
    /// Only match when `from` is bounded by non-word characters, so "a row"
    /// won't fire inside "narrow". Word chars are alphanumerics and `_`.
    pub whole_word: bool,
    /// Match case exactly. When false, matching is case-insensitive (ASCII
    /// folding) but the replacement is inserted verbatim.
    pub case_sensitive: bool,
    /// Lets a rule be kept but turned off without deleting it.
    pub enabled: bool,
}

impl Default for Replacement {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            whole_word: false,
            case_sensitive: false,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PasteMode {
    /// Set clipboard + synthesize Ctrl+V (default; works in nearly every app).
    Clipboard,
    /// Bypass clipboard, type the transcript character-by-character via
    /// SendInput. Use only for hosts that swallow synthesized Ctrl+V.
    Unicode,
}

impl PasteMode {
    /// Every paste mode, in the settings picker's order.
    pub const ALL: [PasteMode; 2] = [PasteMode::Clipboard, PasteMode::Unicode];

    pub fn label(self) -> &'static str {
        match self {
            PasteMode::Clipboard => "Clipboard (Ctrl+V)",
            PasteMode::Unicode => "Type as keystrokes",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    Hold,
    Toggle,
}

impl Activation {
    /// Every activation mode, in the settings picker's order.
    pub const ALL: [Activation; 2] = [Activation::Hold, Activation::Toggle];

    pub fn label(self) -> &'static str {
        match self {
            Activation::Hold => "Hold",
            Activation::Toggle => "Toggle",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    /// Windows' own accent colour, as set under Personalization.
    Windows,
    /// Black and white, like the pill.
    Monochrome,
    /// `Config::accent_color`.
    Custom,
}

impl Accent {
    /// Every accent, in the settings picker's order.
    pub const ALL: [Accent; 3] = [Accent::Windows, Accent::Monochrome, Accent::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Windows => "Windows",
            Accent::Monochrome => "Mono",
            Accent::Custom => "Custom",
        }
    }
}

/// `#rrggbb` (the `#` optional) as `0xrrggbb`.
pub fn parse_hex_color(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    LocalParakeet,
    Groq,
    Openai,
    Elevenlabs,
    Mistral,
    Reson8,
}

impl Provider {
    /// Every Provider, in the settings picker's order.
    pub const ALL: [Provider; 6] = [
        Provider::LocalParakeet,
        Provider::Mistral,
        Provider::Groq,
        Provider::Openai,
        Provider::Elevenlabs,
        Provider::Reson8,
    ];

    /// Human-readable name, shared by the settings UI and the tray tooltip so
    /// the two never disagree about what a provider is called.
    pub fn label(self) -> &'static str {
        match self {
            Provider::LocalParakeet => "Local (Parakeet)",
            Provider::Mistral => "Mistral (Voxtral)",
            Provider::Groq => "Groq",
            Provider::Openai => "OpenAI",
            Provider::Elevenlabs => "ElevenLabs",
            Provider::Reson8 => "Reson8",
        }
    }

    /// The Provider's name in the log and in history. Persisted: a dictated
    /// history entry is credited to the id of the Provider that produced it,
    /// so renaming one splits a user's history in two.
    pub fn id(self) -> &'static str {
        match self {
            Provider::LocalParakeet => "parakeet-local",
            Provider::Mistral => "mistral",
            Provider::Groq => "groq",
            Provider::Openai => "openai",
            Provider::Elevenlabs => "elevenlabs",
            Provider::Reson8 => "reson8",
        }
    }
}

/// The chat service push-to-command asks. Not a **Provider**: it hears no
/// audio, and it has a model setting where a Provider does not (ADR 0004).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatBackend {
    Groq,
    Cerebras,
}

impl ChatBackend {
    /// Every Chat backend, in the settings picker's order.
    pub const ALL: [ChatBackend; 2] = [ChatBackend::Cerebras, ChatBackend::Groq];

    pub fn label(self) -> &'static str {
        match self {
            ChatBackend::Groq => "Groq",
            ChatBackend::Cerebras => "Cerebras",
        }
    }
}

/// A string naming one of `T`'s variants: the variant, or the name itself
/// when this build doesn't know it, for the caller to warn about and replace.
/// A value that isn't a string at all is still an error.
fn known_name<'de, D, T>(
    deserializer: D,
) -> std::result::Result<std::result::Result<T, String>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    use serde::de::IntoDeserializer;

    let name = String::deserialize(deserializer)?;
    let known: std::result::Result<T, serde::de::value::Error> =
        T::deserialize(name.as_str().into_deserializer());
    Ok(known.map_err(|_| name))
}

/// An unrecognised Chat backend loads as no choice at all — Draft's default —
/// for the reason an unrecognised provider loads as local Parakeet: one stale
/// value is not worth the rest of the file.
fn chat_backend_or_default<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<ChatBackend>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(known_name(deserializer)?
        .inspect_err(|name| {
            tracing::warn!(
                chat_backend = %name,
                "unrecognised chat backend in config, using the default"
            )
        })
        .ok())
}

/// An unrecognised provider name is not a corrupt config. It is either a
/// **Provider** that has since been removed, or one a newer build wrote before
/// a rollback; failing the parse would back the whole file up and cost the
/// user their hotkey, Replacements and vocabulary over one stale value. So it
/// loads as local Parakeet, with a warning, and the next save writes that down
/// — a rollback keeps the settings, not the newer Provider.
fn provider_or_local<'de, D>(deserializer: D) -> std::result::Result<Provider, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(known_name(deserializer)?.unwrap_or_else(|name| {
        tracing::warn!(
            provider = %name,
            "unrecognised provider in config, using local Parakeet"
        );
        Provider::LocalParakeet
    }))
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Backslash".into(),
            activation: Activation::Hold,
            provider: Provider::LocalParakeet,
            append_trailing_space: true,
            restore_clipboard: true,
            double_press_lock: true,
            paste_mode: PasteMode::Clipboard,
            input_device: None,
            pre_roll: false,
            replacements: Vec::new(),
            voice_commands: true,
            vocabulary: Vec::new(),
            fallback_to_local: true,
            remove_fillers: false,
            push_to_command: false,
            command_hotkey: "Ctrl+Shift+Backslash".into(),
            repaste: false,
            repaste_hotkey: "Ctrl+Alt+V".into(),
            chat_backend: None,
            chat_model: None,
            accent: Accent::Monochrome,
            accent_color: "#ff8a4c".into(),
            pill: PillConfig::default(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        Ok(Self::load_with_first_run()?.0)
    }

    /// The config as it stands, touching nothing: defaults when there is no
    /// file, an error when it does not parse. For a reader that is not the
    /// app — a console command must neither create the user's config nor
    /// back it up from under the running tray.
    pub fn read() -> Result<Self> {
        Self::read_from(&crate::paths::config_file()?)
    }

    fn read_from(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("couldn't read {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("couldn't parse {}", path.display()))
    }

    /// Returns (config, first_run). `first_run` is true when the config
    /// file did not exist before this call.
    pub fn load_with_first_run() -> Result<(Self, bool)> {
        Self::load_from(&crate::paths::config_file()?)
    }

    /// `load_with_first_run` against an explicit path. A file that exists but
    /// can't be read is an error, never defaults — anything that saves what it
    /// loaded would write those defaults over the user's config. `try_exists`,
    /// not `exists`, for the same reason: a failed existence check is not a
    /// first run.
    fn load_from(path: &Path) -> Result<(Self, bool)> {
        if !path.try_exists()? {
            let cfg = Self::default();
            cfg.save_to(path)?;
            return Ok((cfg, true));
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("couldn't read {}", path.display()))?;
        let cfg: Self = match toml::from_str(&text) {
            Ok(cfg) => cfg,
            Err(e) => {
                // Don't silently overwrite the user's settings on the next save:
                // preserve the unparseable file as a .bak so it can be recovered.
                let backup = path.with_extension("toml.bak");
                if let Err(be) = std::fs::rename(path, &backup) {
                    tracing::warn!(error = %be, "could not back up corrupt config");
                }
                tracing::warn!(
                    error = %e,
                    backup = %backup.display(),
                    "config parse failed, using defaults (corrupt file backed up)"
                );
                Self::default()
            }
        };
        Ok((cfg, false))
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&crate::paths::config_file()?)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        crate::paths::atomic_write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every user upgrading into residency has a config.toml written before
    /// `[pill]` existed. It has to parse, pick the defaults up, and survive a
    /// save/load round trip unchanged — not be backed up as corrupt.
    #[test]
    fn a_config_written_before_the_pill_table_existed_still_parses() {
        let old = "hotkey = \"Ctrl+Backslash\"\n\
                   activation = \"hold\"\n\
                   provider = \"groq\"\n";
        let cfg: Config = toml::from_str(old).expect("old config parses");
        assert_eq!(cfg.hotkey, "Ctrl+Backslash");
        assert_eq!(cfg.provider, Provider::Groq);
        assert_eq!(cfg.pill, PillConfig::default());
    }

    /// Parses `text` with a subscriber attached, returning the config and
    /// everything logged while parsing.
    fn parse_capturing_logs(text: &str) -> (Config, String) {
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = Buf::default();
        let sink = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_ansi(false)
            .finish();
        let cfg = tracing::subscriber::with_default(subscriber, || {
            toml::from_str(text).expect("a config naming an unknown provider parses")
        });
        let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        (cfg, logs)
    }

    /// A **Provider** that has been removed, or one a newer build wrote before
    /// a rollback, is not a corrupt file: it loads as local Parakeet, says so
    /// in the log, and keeps every other key.
    #[test]
    fn a_config_naming_an_unrecognised_provider_keeps_everything_else() {
        for name in ["xai", "something_new"] {
            let text = format!(
                "hotkey = \"Ctrl+Alt+D\"\n\
                 provider = \"{name}\"\n\
                 vocabulary = [\"Reuzehagel\"]\n\
                 [[replacements]]\n\
                 from = \"draft\"\n\
                 to = \"Draft\"\n"
            );
            let (cfg, logs) = parse_capturing_logs(&text);
            assert_eq!(cfg.provider, Provider::LocalParakeet, "{name}");
            assert_eq!(cfg.hotkey, "Ctrl+Alt+D", "{name}");
            assert_eq!(cfg.vocabulary, vec!["Reuzehagel".to_string()], "{name}");
            assert_eq!(cfg.replacements.len(), 1, "{name}");
            assert_eq!(cfg.replacements[0].to, "Draft", "{name}");
            assert!(logs.contains("WARN"), "{name}: {logs}");
            assert!(logs.contains(name), "{name}: {logs}");
        }
    }

    #[test]
    fn a_config_written_before_the_chat_backend_existed_leaves_it_to_draft() {
        let cfg: Config = toml::from_str(
            "push_to_command = true
command_hotkey = \"Ctrl+Alt+C\"
",
        )
        .expect("old config parses");
        assert!(cfg.push_to_command);
        assert_eq!(cfg.command_hotkey, "Ctrl+Alt+C");
        assert_eq!(cfg.chat_backend, None);
        assert_eq!(cfg.chat_model, None);
    }

    #[test]
    fn a_chosen_chat_backend_and_model_round_trip() {
        let cfg = Config {
            chat_backend: Some(ChatBackend::Groq),
            chat_model: Some("vendor/some-model".into()),
            ..Config::default()
        };
        let text = toml::to_string_pretty(&cfg).expect("serialise");
        assert!(text.contains("chat_backend = \"groq\""), "{text}");
        assert_eq!(toml::from_str::<Config>(&text).expect("parses"), cfg);
        // No choice writes no key, rather than a value that means "none".
        let text = toml::to_string_pretty(&Config::default()).expect("serialise");
        assert!(!text.contains("chat_"), "{text}");
    }

    #[test]
    fn an_unrecognised_chat_backend_loads_as_the_default_and_keeps_everything_else() {
        let (cfg, logs) = parse_capturing_logs(
            "hotkey = \"Ctrl+Alt+D\"
             push_to_command = true
             chat_backend = \"openrouter\"
             chat_model = \"some/model\"
",
        );
        assert_eq!(cfg.chat_backend, None);
        assert_eq!(cfg.hotkey, "Ctrl+Alt+D");
        assert!(cfg.push_to_command);
        assert!(logs.contains("WARN"), "{logs}");
        assert!(logs.contains("openrouter"), "{logs}");
        assert!(toml::from_str::<Config>(
            "chat_backend = 3
"
        )
        .is_err());
    }

    /// Tolerating an unknown provider *name* must not make a provider that
    /// isn't a name parse: that is still a broken file, and takes the backup path.
    #[test]
    fn a_provider_that_is_not_a_string_is_still_an_error() {
        assert!(toml::from_str::<Config>("provider = 3\n").is_err());
    }

    /// The table itself is `#[serde(default)]` too, so a `[pill]` section that
    /// exists but is empty (or gains a key this build doesn't know) is not a
    /// parse error either.
    #[test]
    fn an_empty_pill_table_takes_the_defaults() {
        let cfg: Config = toml::from_str("[pill]\n").expect("empty table parses");
        assert_eq!(cfg.pill, PillConfig::default());
    }

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("draft-config-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// A config that exists but can't be read is an error, not defaults: the
    /// Settings window would otherwise offer those defaults to Save, and Save
    /// would write them over the user's real config.
    #[test]
    fn a_config_that_exists_but_cannot_be_read_is_an_error_and_left_alone() {
        let dir = scratch_dir("unreadable");
        let path = dir.join("config.toml");
        // A directory where the file should be: it exists, and reading it fails.
        std::fs::create_dir(&path).expect("stand-in");

        assert!(Config::load_from(&path).is_err());
        assert!(path.is_dir(), "the unreadable config was replaced");
        assert!(!path.with_extension("toml.bak").exists());
    }

    /// A reader that is not the app leaves the user's config exactly as it
    /// found it: a missing one is not created, a corrupt one not backed up.
    #[test]
    fn reading_a_config_creates_and_backs_up_nothing() {
        let dir = scratch_dir("read-only");
        let path = dir.join("config.toml");
        assert_eq!(Config::read_from(&path).unwrap(), Config::default());
        assert!(!path.exists(), "reading created the config");

        std::fs::write(&path, "hotkey = [").unwrap();
        assert!(Config::read_from(&path).is_err());
        assert!(path.exists(), "reading moved the corrupt config");
        assert!(!path.with_extension("toml.bak").exists());
    }

    #[test]
    fn a_missing_config_is_a_first_run_and_writes_the_defaults() {
        let dir = scratch_dir("missing");
        let path = dir.join("config.toml");

        let (cfg, first_run) = Config::load_from(&path).expect("loads");
        assert!(first_run);
        assert_eq!(cfg, Config::default());
        assert!(path.is_file());
    }

    #[test]
    fn a_hex_colour_parses_with_or_without_its_hash() {
        assert_eq!(parse_hex_color("#ff8A4c"), Some(0xff8a4c));
        assert_eq!(parse_hex_color(" 0b0b0c "), Some(0x0b0b0c));
        for bad in ["", "#fff", "#ff8a4cc", "#gg0000", "+ff8a4"] {
            assert_eq!(parse_hex_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_config_round_trips_through_toml() {
        for resident in [true, false] {
            for monitor in MonitorPolicy::ALL {
                let mut cfg = Config::default();
                cfg.pill.resident = resident;
                cfg.pill.monitor = monitor;
                cfg.pill.monitor_pinned_path = (monitor == MonitorPolicy::Pinned)
                    .then(|| r"\\?\DISPLAY#DELL#EDID".to_string());
                let text = toml::to_string_pretty(&cfg).expect("serialise");
                let back: Config = toml::from_str(&text).expect("deserialise");
                assert_eq!(back, cfg, "{text}");
            }
        }
    }

    /// The residency toggle shipped before the monitor policy did, so a config
    /// with `[pill]` but no `monitor` key has to take the default rather than
    /// being backed up as corrupt.
    #[test]
    fn a_pill_table_written_before_the_monitor_policy_takes_its_default() {
        let cfg: Config =
            toml::from_str("[pill]\nresident = false\n").expect("partial table parses");
        assert!(!cfg.pill.resident);
        assert_eq!(cfg.pill.monitor, MonitorPolicy::Focused);
        assert_eq!(cfg.pill.monitor_pinned_path, None);
    }

    /// History entries carry these ids: a rename splits every user's history
    /// between the old name and the new.
    #[test]
    fn the_provider_ids_history_stores_never_change() {
        let ids: Vec<_> = Provider::ALL.iter().map(|p| p.id()).collect();
        assert_eq!(
            ids,
            [
                "parakeet-local",
                "mistral",
                "groq",
                "openai",
                "elevenlabs",
                "reson8"
            ]
        );
    }
}
