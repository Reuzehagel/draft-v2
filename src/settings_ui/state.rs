// What the Settings window edits and how it saves, without the window: the
// config being edited, the API keys, the autostart flag, the snapshot they are
// compared against for "unsaved changes", and the save that writes them out.
// The panes bind to a `Form`'s fields and ask it whether Save is on; nothing
// here knows about the window's toolkit, so it is asserted directly.

use crate::config::{ChatBackend, Config, Provider};
use crate::llm::{self, Chat};
use crate::secrets::{self, KeySlot, KeySource, KeyWrite};
use crate::transcribe::vocabulary;

/// One entry per keyring slot, at the slot's place in `KeySlot::ALL`.
type PerSlot<T> = [T; KeySlot::ALL.len()];

fn index(slot: KeySlot) -> usize {
    KeySlot::ALL
        .iter()
        .position(|&s| s == slot)
        .expect("KeySlot::ALL holds every slot")
}

/// One API key per keyring slot; empty for none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Keys(PerSlot<String>);

impl Keys {
    pub fn get(&self, slot: impl Into<KeySlot>) -> &str {
        &self.0[index(slot.into())]
    }

    pub fn has(&self, slot: impl Into<KeySlot>) -> bool {
        !self.get(slot).trim().is_empty()
    }

    pub fn set(&mut self, slot: impl Into<KeySlot>, key: String) {
        self.0[index(slot.into())] = key;
    }
}

/// The key rows the Commands pane shows while `backend` is chosen: its own
/// key first, then every Chat backend's key that has nowhere else to live —
/// one that isn't also a Provider's, so the Transcription pane never shows
/// it.
pub(super) fn chat_key_slots(backend: ChatBackend) -> Vec<KeySlot> {
    let chosen = KeySlot::from(backend);
    let a_providers = |slot: KeySlot| Provider::ALL.iter().any(|&p| KeySlot::of(p) == Some(slot));
    std::iter::once(chosen)
        .chain(
            ChatBackend::ALL
                .iter()
                .map(|&b| KeySlot::from(b))
                .filter(|&s| s != chosen && !a_providers(s)),
        )
        .collect()
}

/// What the Model dropdown shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModelPick {
    /// A model Draft lists for the backend, by id.
    Listed(&'static str),
    /// Any id, typed and sent as-is.
    Other,
}

/// On-open (and post-save) snapshot used to detect unsaved changes.
struct Snapshot {
    cfg: Config,
    keys: Keys,
    autostart_enabled: bool,
}

/// What's wrong with each hotkey field, as the main process's parser would
/// find it on reload. A spec that fails there is logged and the old binding
/// kept — invisible from here — so Save refuses to write one.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct HotkeyErrors {
    pub dictate: Option<String>,
    /// Only checked while push-to-command is on: that's the only time the main
    /// process parses it, and the only time its field is on screen.
    pub command: Option<String>,
    /// Only checked while Repaste is on, for the same reason.
    pub repaste: Option<String>,
}

impl HotkeyErrors {
    /// Each chord the main process would register (`hotkey::Bindings`) is
    /// parsed, then checked against the ones above it: two of Draft's own
    /// hotkeys on one chord would leave the second failing to register,
    /// silently.
    pub fn of(cfg: &Config) -> Self {
        let live = crate::hotkey::Bindings::of(cfg);
        let mut taken = Vec::new();
        let mut check = |spec: Option<&str>, name: &'static str| match crate::hotkey::parse(spec?) {
            Err(e) => Some(e.to_string()),
            Ok(hk) => match taken.iter().find(|(t, _)| *t == hk) {
                Some((_, owner)) => Some(format!("Already used by the {owner} hotkey.")),
                None => {
                    taken.push((hk, name));
                    None
                }
            },
        };
        HotkeyErrors {
            dictate: check(Some(&live.dictate), "dictation"),
            command: check(live.command.as_deref(), "push-to-command"),
            repaste: check(live.repaste.as_deref(), "Repaste"),
        }
    }

    pub fn is_clear(&self) -> bool {
        self.dictate.is_none() && self.command.is_none() && self.repaste.is_none()
    }
}

/// Why Save is off while there are edits, said wherever Save is offered.
const HOTKEY_BLOCKS_SAVE: &str = "Fix the hotkey before saving.";
const MODEL_BLOCKS_SAVE: &str = "Enter a model id before saving.";
/// What's wrong with an "Other…" model id left empty, under its field.
const MODEL_ID_MISSING: &str = "Enter a model id.";

/// Where a save lands: the config file, the keyring, the autostart entry.
pub(super) trait Store {
    fn save_config(&mut self, cfg: &Config) -> anyhow::Result<()>;
    fn write_key(&mut self, slot: KeySlot, write: &KeyWrite) -> anyhow::Result<()>;
    fn set_autostart(&mut self, enabled: bool) -> anyhow::Result<()>;
}

/// The machine's own: `config.toml`, Windows Credential Manager, HKCU Run.
pub(super) struct SystemStore;

impl Store for SystemStore {
    fn save_config(&mut self, cfg: &Config) -> anyhow::Result<()> {
        cfg.save()
    }

    fn write_key(&mut self, slot: KeySlot, write: &KeyWrite) -> anyhow::Result<()> {
        secrets::apply_write(slot, write)
    }

    fn set_autostart(&mut self, enabled: bool) -> anyhow::Result<()> {
        crate::autostart::set_enabled(enabled)
    }
}

/// The vocabulary's unique terms, and how many of them are used.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct VocabularyCount {
    pub used: usize,
    pub total: usize,
}

impl VocabularyCount {
    /// The note under the vocabulary box, when some terms go unused.
    pub fn caption(&self) -> Option<String> {
        (self.total > self.used).then(|| {
            format!(
                "{} terms — only the first {} are used.",
                self.total, self.used
            )
        })
    }
}

/// Everything the Settings window edits, and what it last loaded or saved.
pub(super) struct Form {
    pub cfg: Config,
    /// Editable text behind `cfg.vocabulary` — one term per line. Edited only
    /// through `edit_vocabulary`, which re-derives the Vec; the buffer keeps
    /// blank lines the user is still typing around.
    vocab_buffer: String,
    pub keys: Keys,
    pub autostart_enabled: bool,
    /// The id typed for "Other…", while that is the model chosen. Edited
    /// only through `edit_other_model`. Not in the snapshot: `cfg.chat_model`
    /// carries what it saves.
    other_model: Option<String>,
    /// Where each key came from, as of open or the last save. Save consults it
    /// through `secrets::key_write` so an environment key is never persisted
    /// and a key that failed to load is never deleted.
    key_sources: PerSlot<KeySource>,
    baseline: Snapshot,
}

impl Form {
    pub fn load(cfg: Config) -> Self {
        let loaded: Vec<_> = KeySlot::ALL
            .into_iter()
            .map(|s| {
                let (key, source) = secrets::load_key_with_source(s);
                (s, key, source)
            })
            .collect();
        Form::new(cfg, loaded, crate::autostart::is_enabled())
    }

    /// `loaded` is each slot's key as loaded, and where it came from.
    pub fn new(
        cfg: Config,
        loaded: impl IntoIterator<Item = (KeySlot, Option<String>, KeySource)>,
        autostart_enabled: bool,
    ) -> Self {
        let mut keys = Keys::default();
        // A slot `loaded` doesn't mention has no key to speak of.
        let mut key_sources = [KeySource::Absent; KeySlot::ALL.len()];
        for (s, key, source) in loaded {
            keys.set(s, key.unwrap_or_default());
            key_sources[index(s)] = source;
        }
        // A chosen model Draft doesn't list opens as "Other…", showing its id.
        let other_model = match (cfg.chat_backend, cfg.chat_model.as_deref()) {
            (Some(b), Some(m)) if llm::listed(b, m).is_none() => Some(m.to_string()),
            _ => None,
        };
        let baseline = Snapshot {
            cfg: cfg.clone(),
            keys: keys.clone(),
            autostart_enabled,
        };
        Form {
            vocab_buffer: cfg.vocabulary.join("\n"),
            cfg,
            keys,
            autostart_enabled,
            other_model,
            key_sources,
            baseline,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            cfg: self.cfg.clone(),
            keys: self.keys.clone(),
            autostart_enabled: self.autostart_enabled,
        }
    }

    pub fn hotkey_errors(&self) -> HotkeyErrors {
        HotkeyErrors::of(&self.cfg)
    }

    pub fn is_dirty(&self) -> bool {
        let b = &self.baseline;
        self.cfg != b.cfg || self.keys != b.keys || self.autostart_enabled != b.autostart_enabled
    }

    /// What's wrong with the typed model id. Only an empty one is: Draft
    /// can't know which ids a backend serves.
    pub fn model_error(&self) -> Option<&'static str> {
        self.other_model
            .as_deref()
            .is_some_and(|m| m.trim().is_empty())
            .then_some(MODEL_ID_MISSING)
    }

    /// Why Save is off despite edits. The field at fault may be on a pane the
    /// user has since left, so this is said wherever Save is offered.
    pub fn save_blocker(&self) -> Option<&'static str> {
        if !self.hotkey_errors().is_clear() {
            Some(HOTKEY_BLOCKS_SAVE)
        } else if self.model_error().is_some() {
            Some(MODEL_BLOCKS_SAVE)
        } else {
            None
        }
    }

    /// Save is offered only when there's something to save and nothing in it
    /// the main process would refuse.
    pub fn can_save(&self) -> bool {
        self.is_dirty() && self.save_blocker().is_none()
    }

    /// The Chat backend and model push-to-command asks once this form is
    /// saved: Draft's pick by the keys held here, until the user chooses.
    pub fn chat(&self) -> Chat {
        Chat::resolve(self.cfg.chat_backend, self.cfg.chat_model.as_deref(), |b| {
            self.keys.has(b)
        })
    }

    pub fn model_pick(&self) -> ModelPick {
        let chat = self.chat();
        match (&self.other_model, llm::listed(chat.backend, &chat.model)) {
            (None, Some(m)) => ModelPick::Listed(m.id),
            _ => ModelPick::Other,
        }
    }

    /// Whether the model push-to-command would ask is one Draft doesn't list
    /// for its backend — sent without the listed models' request settings.
    /// An id typed under "Other…" can still be a listed one.
    pub fn model_is_unlisted(&self) -> bool {
        let chat = self.chat();
        llm::listed(chat.backend, &chat.model).is_none()
    }

    /// Edit the id typed for "Other…" with `edit`; a change carries over to
    /// `cfg.chat_model`, sent as typed less the edges. `None`, and `edit`
    /// isn't run, while a listed model is chosen.
    pub fn edit_other_model<R>(&mut self, edit: impl FnOnce(&mut String) -> R) -> Option<R> {
        let id = self.other_model.as_mut()?;
        let before = id.clone();
        let r = edit(id);
        if *id != before {
            self.cfg.chat_model = Some(id.trim().to_string());
        }
        Some(r)
    }

    /// The key the chosen backend needs and this form doesn't hold.
    pub fn missing_chat_key(&self) -> Option<KeySlot> {
        let backend = self.chat().backend;
        (!self.keys.has(backend)).then_some(KeySlot::from(backend))
    }

    /// Choosing a backend asks its default model.
    pub fn choose_backend(&mut self, backend: ChatBackend) {
        if backend != self.chat().backend {
            self.choose(backend, llm::default_model(backend));
        }
    }

    pub fn choose_model(&mut self, pick: ModelPick) {
        let backend = self.chat().backend;
        match pick {
            ModelPick::Listed(id) => self.choose(backend, id),
            ModelPick::Other if self.other_model.is_none() => {
                self.other_model = Some(String::new());
                self.cfg.chat_backend = Some(backend);
                self.cfg.chat_model = Some(String::new());
            }
            ModelPick::Other => {}
        }
    }

    /// A listed choice. Always written down, even when it is what Draft
    /// would pick: a choice the user made must not move when a key does.
    fn choose(&mut self, backend: ChatBackend, model: &str) {
        self.other_model = None;
        self.cfg.chat_backend = Some(backend);
        self.cfg.chat_model = Some(model.to_string());
    }

    /// Edit the vocabulary's text with `edit`; a change carries over to
    /// `cfg.vocabulary`, one term per non-blank line, trimmed.
    pub fn edit_vocabulary<R>(&mut self, edit: impl FnOnce(&mut String) -> R) -> R {
        let before = self.vocab_buffer.clone();
        let r = edit(&mut self.vocab_buffer);
        if self.vocab_buffer == before {
            return r;
        }
        self.cfg.vocabulary = self
            .vocab_buffer
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        r
    }

    /// Append `terms`, trimmed, skipping blanks.
    pub fn add_terms(&mut self, terms: impl IntoIterator<Item = String>) {
        let terms: Vec<String> = terms
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if !terms.is_empty() {
            let mut v = self.cfg.vocabulary.clone();
            v.extend(terms);
            self.set_terms(v);
        }
    }

    /// Remove the term at `i` in `cfg.vocabulary`, which is how the chips
    /// number them.
    pub fn remove_term(&mut self, i: usize) {
        let mut v = self.cfg.vocabulary.clone();
        if i < v.len() {
            v.remove(i);
            self.set_terms(v);
        }
    }

    /// Move the term at `from` to sit at `to`, so the important ones can be
    /// put first.
    pub fn move_term(&mut self, from: usize, to: usize) {
        let mut v = self.cfg.vocabulary.clone();
        if from < v.len() && to < v.len() {
            let term = v.remove(from);
            v.insert(to, term);
            self.set_terms(v);
        }
    }

    /// `edit_vocabulary` drops the blanks on the way back.
    fn set_terms(&mut self, terms: Vec<String>) {
        self.edit_vocabulary(|text| *text = terms.join("\n"));
    }

    /// How many vocabulary terms a Provider is handed, of how many the list
    /// holds — counted by the same normalisation the transcription path uses.
    pub fn vocabulary_count(&self) -> VocabularyCount {
        let total = vocabulary::unique_terms(&self.cfg.vocabulary).len();
        VocabularyCount {
            used: total.min(vocabulary::MAX_TERMS),
            total,
        }
    }

    /// The form as it was at open or the last save: every edit since thrown
    /// away. Keys keep the sources the last save left them with, so a
    /// discarded edit can't turn into a write.
    pub fn reverted(&self) -> Form {
        let b = &self.baseline;
        let loaded = KeySlot::ALL.into_iter().map(|s| {
            let key = b.keys.get(s);
            let key = (!key.is_empty()).then(|| key.to_string());
            (s, key, self.key_sources[index(s)])
        });
        Form::new(b.cfg.clone(), loaded, b.autostart_enabled)
    }

    /// Writes everything out; `Err` is the message to show. Stops at the first
    /// failure, with what did land already counted as saved.
    pub fn save(&mut self, store: &mut impl Store) -> Result<(), String> {
        store
            .save_config(&self.cfg)
            .map_err(|e| format!("Couldn't save settings: {e}"))?;
        for (s, source) in KeySlot::ALL.into_iter().zip(self.key_sources.iter_mut()) {
            let Some(write) =
                secrets::key_write(self.baseline.keys.get(s), self.keys.get(s), *source)
            else {
                continue;
            };
            store
                .write_key(s, &write)
                .map_err(|e| format!("Couldn't save the {} API key: {e}", s.label()))?;
            // Advance this key's baseline now, not with the rest: if a later
            // step fails, the next save must compare against what the keyring
            // holds, or a Remove made in between would read as "no edit".
            *source = write.leaves();
            self.baseline.keys.set(s, self.keys.get(s).to_string());
        }
        store
            .set_autostart(self.autostart_enabled)
            .map_err(|e| format!("Couldn't change Start with Windows: {e}"))?;
        self.baseline = self.snapshot();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeStore {
        config: Option<Config>,
        keys: Vec<(KeySlot, KeyWrite)>,
        autostart: Option<bool>,
        /// "config", "keyring" or "autostart": that write fails.
        fail: Option<&'static str>,
    }

    impl FakeStore {
        fn check(&self, what: &str) -> anyhow::Result<()> {
            match self.fail {
                Some(f) if f == what => Err(anyhow::anyhow!("{what} is broken")),
                _ => Ok(()),
            }
        }
    }

    impl Store for FakeStore {
        fn save_config(&mut self, cfg: &Config) -> anyhow::Result<()> {
            self.check("config")?;
            self.config = Some(cfg.clone());
            Ok(())
        }

        fn write_key(&mut self, slot: KeySlot, write: &KeyWrite) -> anyhow::Result<()> {
            self.check("keyring")?;
            self.keys.push((slot, write.clone()));
            Ok(())
        }

        fn set_autostart(&mut self, enabled: bool) -> anyhow::Result<()> {
            self.check("autostart")?;
            self.autostart = Some(enabled);
            Ok(())
        }
    }

    fn form() -> Form {
        Form::new(Config::default(), [], false)
    }

    const GROQ: KeySlot = KeySlot::Groq;

    fn with_keys(keys: &[(KeySlot, &str, KeySource)]) -> Form {
        with_config_and_keys(Config::default(), keys)
    }

    fn with_config_and_keys(cfg: Config, keys: &[(KeySlot, &str, KeySource)]) -> Form {
        let loaded = keys
            .iter()
            .map(|&(s, k, source)| (s, (!k.is_empty()).then(|| k.to_string()), source));
        Form::new(cfg, loaded, false)
    }

    #[test]
    fn a_form_as_loaded_has_nothing_to_save() {
        let form = with_keys(&[(GROQ, "gsk", KeySource::Keyring)]);
        assert_eq!(form.keys.get(KeySlot::Groq), "gsk");
        assert!(!form.is_dirty());
        assert!(!form.can_save());
    }

    #[test]
    fn an_edit_is_unsaved_until_it_is_saved() {
        let mut form = form();
        form.cfg.append_trailing_space = !form.cfg.append_trailing_space;
        assert!(form.is_dirty());
        assert!(form.can_save());

        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        assert_eq!(store.config.as_ref(), Some(&form.cfg));
        assert_eq!(store.autostart, Some(false));
        assert!(!form.is_dirty());
    }

    #[test]
    fn editing_a_setting_back_leaves_nothing_to_save() {
        let mut form = form();
        form.autostart_enabled = true;
        assert!(form.is_dirty());
        form.autostart_enabled = false;
        assert!(!form.is_dirty());
    }

    #[test]
    fn reverting_throws_away_every_edit_since_the_last_save() {
        let mut form = with_keys(&[(GROQ, "gsk", KeySource::Keyring)]);
        form.cfg.append_trailing_space = !form.cfg.append_trailing_space;
        assert_eq!(form.save(&mut FakeStore::default()), Ok(()));
        let saved = form.cfg.clone();

        form.cfg.hotkey = "Ctrl+Alt+D".into();
        form.keys.set(GROQ, String::new());
        form.autostart_enabled = true;
        form.edit_vocabulary(|t| t.push_str("Reson8"));
        let mut form = form.reverted();

        assert!(!form.is_dirty());
        assert_eq!(form.cfg, saved);
        assert_eq!(form.keys.get(GROQ), "gsk");
        assert!(!form.autostart_enabled);
        assert_eq!(form.edit_vocabulary(|t| t.clone()), "");
    }

    #[test]
    fn a_bad_hotkey_blocks_save() {
        let mut form = form();
        form.cfg.hotkey = "Ctrl+Bakslash".into();
        assert!(form.is_dirty());
        assert!(!form.can_save());
    }

    #[test]
    fn save_writes_only_the_keys_that_were_edited() {
        let mut form = with_keys(&[
            (GROQ, "gsk-old", KeySource::Keyring),
            (KeySlot::Openai, "sk", KeySource::Keyring),
        ]);
        form.keys.set(GROQ, "gsk-new".into());
        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        assert_eq!(store.keys, vec![(GROQ, KeyWrite::Set("gsk-new".into()))]);
    }

    #[test]
    fn clearing_a_key_from_the_environment_writes_nothing() {
        let mut form = with_keys(&[(GROQ, "gsk-env", KeySource::Environment)]);
        form.keys.set(KeySlot::Groq, String::new());
        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        assert_eq!(store.keys, vec![]);
    }

    /// A key added and saved is in the keyring now, so removing it later in
    /// the same window deletes it.
    #[test]
    fn a_key_saved_in_this_window_can_be_removed_in_it() {
        let mut form = form();
        form.keys.set(KeySlot::Mistral, "m".into());
        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        form.keys.set(KeySlot::Mistral, String::new());
        assert_eq!(form.save(&mut store), Ok(()));
        assert_eq!(
            store.keys,
            vec![
                (KeySlot::Mistral, KeyWrite::Set("m".into())),
                (KeySlot::Mistral, KeyWrite::Delete),
            ]
        );
    }

    #[test]
    fn a_failed_config_save_writes_nothing_else_and_stays_unsaved() {
        let mut form = form();
        form.autostart_enabled = true;
        form.keys.set(GROQ, "gsk".into());
        let mut store = FakeStore {
            fail: Some("config"),
            ..Default::default()
        };
        let err = form.save(&mut store).unwrap_err();
        assert!(err.starts_with("Couldn't save settings: "), "{err}");
        assert_eq!(store.keys, vec![]);
        assert_eq!(store.autostart, None);
        assert!(form.is_dirty());
    }

    #[test]
    fn a_failed_keyring_write_names_the_provider() {
        let mut form = form();
        form.keys.set(GROQ, "gsk".into());
        let mut store = FakeStore {
            fail: Some("keyring"),
            ..Default::default()
        };
        let err = form.save(&mut store).unwrap_err();
        assert!(err.starts_with("Couldn't save the Groq API key: "), "{err}");
        assert!(form.is_dirty());
    }

    /// The retry compares against what the keyring holds: a key that landed
    /// before a later step failed is not written again.
    #[test]
    fn a_key_saved_before_a_later_failure_is_not_written_again() {
        let mut form = form();
        form.keys.set(GROQ, "gsk".into());
        form.autostart_enabled = true;
        let mut store = FakeStore {
            fail: Some("autostart"),
            ..Default::default()
        };
        let err = form.save(&mut store).unwrap_err();
        assert!(
            err.starts_with("Couldn't change Start with Windows: "),
            "{err}"
        );
        assert!(form.is_dirty(), "autostart is still unsaved");

        store.fail = None;
        assert_eq!(form.save(&mut store), Ok(()));
        assert_eq!(store.keys, vec![(GROQ, KeyWrite::Set("gsk".into()))]);
        assert_eq!(store.autostart, Some(true));
        assert!(!form.is_dirty());
    }

    /// A blank term from a hand-edited config.toml is drawn as a chip of its
    /// own, so the chips' numbers count it.
    #[test]
    fn a_chip_edits_the_term_at_its_own_place() {
        let cfg = Config {
            vocabulary: vec!["".into(), "Janssen".into(), "kubectl".into()],
            ..Config::default()
        };
        let mut form = Form::new(cfg.clone(), [], false);
        form.remove_term(1);
        assert_eq!(form.cfg.vocabulary, ["kubectl"]);

        let mut form = Form::new(cfg, [], false);
        form.move_term(2, 1);
        assert_eq!(form.cfg.vocabulary, ["kubectl", "Janssen"]);
        form.move_term(0, 1);
        assert_eq!(form.cfg.vocabulary, ["Janssen", "kubectl"]);

        form.add_terms([" Reson8 ".to_string(), "  ".to_string()]);
        assert_eq!(form.cfg.vocabulary, ["Janssen", "kubectl", "Reson8"]);
    }

    #[test]
    fn the_vocabulary_is_one_trimmed_term_per_non_blank_line() {
        let mut form = form();
        form.edit_vocabulary(|text| *text = "  Janssen \n\n\tkubectl\n   \nReson8".into());
        assert_eq!(form.cfg.vocabulary, ["Janssen", "kubectl", "Reson8"]);
        assert!(form.is_dirty());
    }

    #[test]
    fn the_vocabulary_opens_one_term_per_line() {
        let cfg = Config {
            vocabulary: vec!["Janssen".into(), "kubectl".into()],
            ..Config::default()
        };
        let shown = Form::new(cfg, [], false).edit_vocabulary(|text| text.clone());
        assert_eq!(shown, "Janssen\nkubectl");
    }

    /// A blank line typed on the way to the next term is not an edit.
    #[test]
    fn a_blank_line_in_the_vocabulary_is_not_an_unsaved_change() {
        let cfg = Config {
            vocabulary: vec!["Janssen".into()],
            ..Config::default()
        };
        let mut form = Form::new(cfg, [], false);
        form.edit_vocabulary(|text| text.push('\n'));
        assert!(!form.is_dirty());
    }

    fn with_vocabulary(terms: impl IntoIterator<Item = String>) -> Form {
        let cfg = Config {
            vocabulary: terms.into_iter().collect(),
            ..Config::default()
        };
        Form::new(cfg, [], false)
    }

    const MAX: usize = vocabulary::MAX_TERMS;

    #[test]
    fn one_term_past_the_limit_is_captioned() {
        let form = with_vocabulary((0..=MAX).map(|i| format!("term{i}")));
        assert_eq!(
            form.vocabulary_count(),
            VocabularyCount {
                used: MAX,
                total: MAX + 1
            }
        );
        let caption = form.vocabulary_count().caption().expect("a caption");
        assert!(caption.contains(&(MAX + 1).to_string()), "{caption}");
        assert!(caption.contains(&MAX.to_string()), "{caption}");
    }

    #[test]
    fn terms_up_to_the_limit_are_not_captioned() {
        let form = with_vocabulary((0..MAX).map(|i| format!("term{i}")));
        assert_eq!(form.vocabulary_count().caption(), None);
    }

    #[test]
    fn repeats_do_not_count_toward_the_caption() {
        let terms = (0..MAX).map(|i| format!("term{i}"));
        let form = with_vocabulary(terms.clone().chain(terms.take(20)));
        assert_eq!(form.vocabulary_count().total, MAX);
        assert_eq!(form.vocabulary_count().caption(), None);
    }

    #[test]
    fn a_bad_dictation_hotkey_is_flagged_on_its_own_field() {
        let cfg = Config {
            hotkey: "Ctrl+Bakslash".into(),
            ..Config::default()
        };
        let errs = HotkeyErrors::of(&cfg);
        assert!(errs.dictate.as_deref().unwrap().contains("Bakslash"));
        assert_eq!(errs.command, None);
        assert!(!errs.is_clear());
    }

    #[test]
    fn a_bad_command_hotkey_is_flagged_while_push_to_command_is_on() {
        let cfg = Config {
            push_to_command: true,
            command_hotkey: "Ctrl+Shift".into(),
            ..Config::default()
        };
        let errs = HotkeyErrors::of(&cfg);
        assert_eq!(errs.dictate, None);
        assert!(errs.command.is_some());
        assert!(!errs.is_clear());
    }

    /// The main process never parses the command chord with push-to-command
    /// off, and the field isn't on screen — so it can't block Save either.
    #[test]
    fn a_bad_command_hotkey_is_ignored_while_push_to_command_is_off() {
        let cfg = Config {
            push_to_command: false,
            command_hotkey: "nonsense".into(),
            ..Config::default()
        };
        assert!(HotkeyErrors::of(&cfg).is_clear());
    }

    #[test]
    fn the_default_repaste_hotkey_is_clear_beside_the_others() {
        let cfg = Config {
            push_to_command: true,
            repaste: true,
            ..Config::default()
        };
        assert!(HotkeyErrors::of(&cfg).is_clear());
    }

    /// Spelled differently, the same chord: the second field names the first.
    #[test]
    fn a_chord_another_hotkey_already_uses_is_flagged_on_the_later_field() {
        let cfg = Config {
            push_to_command: true,
            repaste: true,
            command_hotkey: "Ctrl+Backslash".into(),
            repaste_hotkey: "control + \\".into(),
            ..Config::default()
        };
        let errs = HotkeyErrors::of(&cfg);
        assert_eq!(errs.dictate, None);
        assert_eq!(
            errs.command.as_deref(),
            Some("Already used by the dictation hotkey.")
        );
        assert_eq!(
            errs.repaste.as_deref(),
            Some("Already used by the dictation hotkey.")
        );
    }

    #[test]
    fn a_clash_with_a_hotkey_that_is_off_is_no_clash() {
        let cfg = Config {
            push_to_command: false,
            repaste: true,
            repaste_hotkey: Config::default().command_hotkey,
            ..Config::default()
        };
        assert!(HotkeyErrors::of(&cfg).is_clear());
    }

    /// Typed into this window and not yet saved, a key still moves the pick:
    /// the pane shows what push-to-command would ask once saved.
    #[test]
    fn a_key_typed_in_this_window_moves_the_default_backend() {
        let mut form = with_keys(&[(GROQ, "gsk", KeySource::Keyring)]);
        assert_eq!(form.chat().backend, ChatBackend::Groq);
        form.keys.set(KeySlot::Cerebras, "csk".into());
        assert_eq!(form.chat().backend, ChatBackend::Cerebras);
        assert_eq!(form.cfg.chat_backend, None, "still Draft's pick");
    }

    #[test]
    fn a_chosen_backend_and_model_round_trip_through_save_and_the_dirty_check() {
        let mut form = form();
        form.choose_backend(ChatBackend::Groq);
        assert_eq!(form.cfg.chat_backend, Some(ChatBackend::Groq));
        assert_eq!(form.cfg.chat_model.as_deref(), Some(llm::GROQ_GPT_OSS_120B));
        assert!(form.can_save());

        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        let saved = store.config.clone().unwrap();
        assert_eq!(saved.chat_backend, Some(ChatBackend::Groq));
        assert!(!form.is_dirty());

        let reopened = Form::new(saved, [], false);
        assert_eq!(reopened.chat(), form.chat());
        assert_eq!(
            reopened.model_pick(),
            ModelPick::Listed(llm::GROQ_GPT_OSS_120B)
        );
        assert!(!reopened.is_dirty());
    }

    #[test]
    fn a_listed_model_is_chosen_on_the_backend_shown() {
        let mut form = form();
        assert_eq!(form.model_pick(), ModelPick::Listed(llm::QWEN_3_8_27B));
        form.choose_model(ModelPick::Listed(llm::CEREBRAS_GPT_OSS_120B));
        assert_eq!(form.cfg.chat_backend, Some(ChatBackend::Cerebras));
        assert_eq!(
            form.cfg.chat_model.as_deref(),
            Some(llm::CEREBRAS_GPT_OSS_120B)
        );
        assert_eq!(
            form.model_pick(),
            ModelPick::Listed(llm::CEREBRAS_GPT_OSS_120B)
        );
        assert!(form.is_dirty());
    }

    /// Choosing a backend asks its default: a model id means nothing on a
    /// backend that doesn't serve it.
    #[test]
    fn choosing_another_backend_asks_its_default_model() {
        let mut form = form();
        form.choose_model(ModelPick::Listed(llm::CEREBRAS_GPT_OSS_120B));
        form.choose_backend(ChatBackend::Groq);
        assert_eq!(form.chat().model, llm::GROQ_GPT_OSS_120B);
        form.choose_backend(ChatBackend::Cerebras);
        assert_eq!(form.chat().model, llm::QWEN_3_8_27B);
    }

    /// A choice the user made is written down even when it is Draft's pick,
    /// so it can't move to another backend when a key is added or removed.
    #[test]
    fn choosing_what_draft_already_picks_is_still_a_choice() {
        let mut form = form();
        form.choose_model(ModelPick::Listed(llm::CEREBRAS_GPT_OSS_120B));
        form.choose_model(ModelPick::Listed(llm::QWEN_3_8_27B));
        assert_eq!(form.cfg.chat_backend, Some(ChatBackend::Cerebras));
        assert!(form.is_dirty());
        form.keys.set(GROQ, "gsk".into());
        assert_eq!(form.chat().backend, ChatBackend::Cerebras);
    }

    #[test]
    fn a_choice_already_saved_stays_a_choice_when_picked_again() {
        let cfg = Config {
            chat_backend: Some(ChatBackend::Cerebras),
            chat_model: Some(llm::CEREBRAS_GPT_OSS_120B.into()),
            ..Config::default()
        };
        let mut form = Form::new(cfg, [], false);
        form.choose_model(ModelPick::Listed(llm::QWEN_3_8_27B));
        assert_eq!(form.cfg.chat_backend, Some(ChatBackend::Cerebras));
        form.choose_model(ModelPick::Listed(llm::CEREBRAS_GPT_OSS_120B));
        assert!(!form.is_dirty());
    }

    #[test]
    fn other_saves_the_id_as_typed_and_blocks_save_while_it_is_empty() {
        let mut form = form();
        form.choose_model(ModelPick::Other);
        assert_eq!(form.model_pick(), ModelPick::Other);
        assert_eq!(form.model_error(), Some(MODEL_ID_MISSING));
        assert_eq!(form.save_blocker(), Some(MODEL_BLOCKS_SAVE));
        assert!(form.is_dirty());
        assert!(!form.can_save());

        form.edit_other_model(|id| *id = "  vendor/next-model ".into());
        assert_eq!(form.model_error(), None);
        assert!(form.can_save());

        let mut store = FakeStore::default();
        assert_eq!(form.save(&mut store), Ok(()));
        let saved = store.config.unwrap();
        assert_eq!(saved.chat_backend, Some(ChatBackend::Cerebras));
        assert_eq!(saved.chat_model.as_deref(), Some("vendor/next-model"));
        assert!(!form.is_dirty());

        let mut reopened = Form::new(saved, [], false);
        assert_eq!(reopened.model_pick(), ModelPick::Other);
        assert_eq!(
            reopened.edit_other_model(|id| id.clone()).as_deref(),
            Some("vendor/next-model")
        );
        assert!(!reopened.is_dirty());
    }

    #[test]
    fn a_listed_id_typed_under_other_is_not_unlisted() {
        let mut form = form();
        assert!(!form.model_is_unlisted());
        form.choose_model(ModelPick::Other);
        form.edit_other_model(|id| *id = "vendor/next-model".into());
        assert!(form.model_is_unlisted());
        form.edit_other_model(|id| *id = llm::CEREBRAS_GPT_OSS_120B.into());
        assert!(!form.model_is_unlisted());
    }

    #[test]
    fn choosing_a_listed_model_after_other_drops_the_typed_id() {
        let mut form = form();
        form.choose_model(ModelPick::Other);
        form.choose_model(ModelPick::Listed(llm::QWEN_3_8_27B));
        assert_eq!(form.model_pick(), ModelPick::Listed(llm::QWEN_3_8_27B));
        assert_eq!(form.model_error(), None);
        assert_eq!(form.edit_other_model(|_| ()), None);
        assert!(form.can_save());
    }

    #[test]
    fn the_missing_key_is_the_chosen_backends() {
        assert_eq!(form().missing_chat_key(), Some(KeySlot::Cerebras));
        let mut form = with_keys(&[(GROQ, "gsk", KeySource::Keyring)]);
        assert_eq!(form.missing_chat_key(), None);
        form.choose_backend(ChatBackend::Cerebras);
        assert_eq!(form.missing_chat_key(), Some(KeySlot::Cerebras));
        form.keys.set(KeySlot::Cerebras, "csk".into());
        assert_eq!(form.missing_chat_key(), None);

        let cfg = Config {
            chat_backend: Some(ChatBackend::Groq),
            ..Config::default()
        };
        let form = with_config_and_keys(cfg, &[(KeySlot::Cerebras, "csk", KeySource::Keyring)]);
        assert_eq!(form.missing_chat_key(), Some(GROQ));
    }

    /// Cerebras's key has no Provider to live under, so it is on the Commands
    /// pane whichever backend is chosen; Groq's joins it while Groq is.
    #[test]
    fn the_commands_pane_shows_the_chosen_key_then_keys_with_no_other_home() {
        assert_eq!(chat_key_slots(ChatBackend::Cerebras), [KeySlot::Cerebras]);
        assert_eq!(
            chat_key_slots(ChatBackend::Groq),
            [KeySlot::Groq, KeySlot::Cerebras]
        );
    }

    /// Opening the window over a model id with stray edges, or a vocabulary
    /// with a blank term, is not itself an edit: the text is only re-read
    /// once it changes.
    #[test]
    fn drawing_an_unedited_field_leaves_nothing_to_save() {
        let cfg = Config {
            chat_backend: Some(ChatBackend::Cerebras),
            chat_model: Some(" vendor/model ".into()),
            vocabulary: vec!["Janssen".into(), String::new()],
            ..Config::default()
        };
        let mut form = Form::new(cfg, [], false);
        form.edit_other_model(|_| ());
        form.edit_vocabulary(|_| ());
        assert!(!form.is_dirty());
    }
}
