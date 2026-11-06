// API keys live in the OS keyring (Windows Credential Manager), not in
// config.toml. Service name is "Draft"; the "username" slot is the key's
// tag — e.g. ("Draft", "mistral_api_key"). Environment variables (e.g.
// MISTRAL_API_KEY) are checked first as a dev-friendly override, and are
// never written back.

use crate::config::{ChatBackend, Provider};

const SERVICE: &str = "Draft";

/// One API key's place in the keyring: one per **Provider** that takes a key,
/// plus Cerebras, which is a **Chat backend** and not a Provider. The Groq Chat
/// backend has no slot of its own — it uses the Groq Provider's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySlot {
    Mistral,
    Groq,
    Openai,
    Elevenlabs,
    Reson8,
    Cerebras,
}

impl KeySlot {
    /// Every slot: the Providers' in their picker order, then Cerebras.
    pub const ALL: [KeySlot; 6] = [
        KeySlot::Mistral,
        KeySlot::Groq,
        KeySlot::Openai,
        KeySlot::Elevenlabs,
        KeySlot::Reson8,
        KeySlot::Cerebras,
    ];

    /// The slot `provider`'s key lives in; `None` for one that takes no key.
    pub fn of(provider: Provider) -> Option<KeySlot> {
        match provider {
            Provider::LocalParakeet => None,
            Provider::Mistral => Some(KeySlot::Mistral),
            Provider::Groq => Some(KeySlot::Groq),
            Provider::Openai => Some(KeySlot::Openai),
            Provider::Elevenlabs => Some(KeySlot::Elevenlabs),
            Provider::Reson8 => Some(KeySlot::Reson8),
        }
    }

    /// What the key belongs to, where a user sees it.
    pub fn label(self) -> &'static str {
        match self {
            KeySlot::Mistral => Provider::Mistral.label(),
            KeySlot::Groq => Provider::Groq.label(),
            KeySlot::Openai => Provider::Openai.label(),
            KeySlot::Elevenlabs => Provider::Elevenlabs.label(),
            KeySlot::Reson8 => Provider::Reson8.label(),
            KeySlot::Cerebras => ChatBackend::Cerebras.label(),
        }
    }

    /// The key's user-facing name: "<label> API key".
    pub fn key_name(self) -> String {
        format!("{} API key", self.label())
    }

    /// The keyring entry's name. Persisted in every user's Credential
    /// Manager: renaming one orphans the keys already stored under it.
    pub fn keyring_name(self) -> &'static str {
        match self {
            KeySlot::Mistral => "mistral_api_key",
            KeySlot::Groq => "groq_api_key",
            KeySlot::Openai => "openai_api_key",
            KeySlot::Elevenlabs => "elevenlabs_api_key",
            KeySlot::Reson8 => "reson8_api_key",
            KeySlot::Cerebras => "cerebras_api_key",
        }
    }

    /// The environment variable that overrides the keyring: the entry's name,
    /// upper-cased (`MISTRAL_API_KEY`).
    pub fn env_var(self) -> String {
        self.keyring_name().to_ascii_uppercase()
    }
}

impl From<ChatBackend> for KeySlot {
    fn from(b: ChatBackend) -> Self {
        match b {
            ChatBackend::Groq => KeySlot::Groq,
            ChatBackend::Cerebras => KeySlot::Cerebras,
        }
    }
}

/// Where a loaded key came from. The Settings window needs this to know
/// which keys are the user's to write back: a key from the environment is a
/// dev override, and one the keyring failed to hand over is not "no key".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    Environment,
    Keyring,
    Absent,
    Unreadable,
}

pub fn load_key(slot: impl Into<KeySlot>) -> Option<String> {
    load_key_with_source(slot).0
}

pub fn load_key_with_source(slot: impl Into<KeySlot>) -> (Option<String>, KeySource) {
    let slot = slot.into();
    if let Ok(v) = std::env::var(slot.env_var()) {
        if !v.trim().is_empty() {
            return (Some(v), KeySource::Environment);
        }
    }
    let entry = match keyring::Entry::new(SERVICE, slot.keyring_name()) {
        Ok(entry) => entry,
        Err(e) => {
            tracing::warn!(error = %e, slot = slot.keyring_name(), "keyring entry unavailable");
            return (None, KeySource::Unreadable);
        }
    };
    match entry.get_password() {
        Ok(v) if v.trim().is_empty() => (None, KeySource::Absent),
        Ok(v) => (Some(v), KeySource::Keyring),
        Err(keyring::Error::NoEntry) => (None, KeySource::Absent),
        Err(e) => {
            tracing::warn!(error = %e, slot = slot.keyring_name(), "keyring key unreadable");
            (None, KeySource::Unreadable)
        }
    }
}

/// What a save does to one keyring slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyWrite {
    Set(String),
    Delete,
}

impl KeyWrite {
    /// Where the key stands once this write has landed.
    pub fn leaves(&self) -> KeySource {
        match self {
            KeyWrite::Set(_) => KeySource::Keyring,
            KeyWrite::Delete => KeySource::Absent,
        }
    }
}

/// Which write, if any, a save owes one key: `baseline` is what the window
/// loaded (or last saved), `current` what it holds now. Only an edit is
/// written, and only a key that came from the keyring is ever deleted —
/// clearing an environment key, or one that failed to load, must not reach
/// whatever credential sits behind it.
pub fn key_write(baseline: &str, current: &str, source: KeySource) -> Option<KeyWrite> {
    if current == baseline {
        return None;
    }
    if !current.trim().is_empty() {
        return Some(KeyWrite::Set(current.to_string()));
    }
    (source == KeySource::Keyring).then_some(KeyWrite::Delete)
}

pub fn apply_write(slot: KeySlot, write: &KeyWrite) -> anyhow::Result<()> {
    let entry = keyring::Entry::new(SERVICE, slot.keyring_name())?;
    match write {
        KeyWrite::Set(value) => entry.set_password(value)?,
        KeyWrite::Delete => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(e) => return Err(e.into()),
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_that_takes_a_key_has_a_slot_listed() {
        for p in Provider::ALL {
            if let Some(slot) = KeySlot::of(p) {
                assert!(KeySlot::ALL.contains(&slot), "{p:?}");
            }
        }
        for b in ChatBackend::ALL {
            assert!(KeySlot::ALL.contains(&KeySlot::from(b)), "{b:?}");
        }
    }

    /// These names are persisted in users' Credential Managers and read from
    /// their environments: a rename orphans every key stored under the old one.
    #[test]
    fn the_stored_key_names_never_change() {
        let names: Vec<_> = KeySlot::ALL.iter().map(|s| s.keyring_name()).collect();
        assert_eq!(
            names,
            [
                "mistral_api_key",
                "groq_api_key",
                "openai_api_key",
                "elevenlabs_api_key",
                "reson8_api_key",
                "cerebras_api_key"
            ]
        );
        assert_eq!(KeySlot::Cerebras.env_var(), "CEREBRAS_API_KEY");
    }

    #[test]
    fn an_unedited_key_is_never_written() {
        for source in [
            KeySource::Environment,
            KeySource::Keyring,
            KeySource::Absent,
            KeySource::Unreadable,
        ] {
            assert_eq!(key_write("k", "k", source), None, "{source:?}");
            assert_eq!(key_write("", "", source), None, "{source:?}");
        }
    }

    #[test]
    fn clearing_a_stored_key_deletes_it() {
        assert_eq!(
            key_write("stored", "", KeySource::Keyring),
            Some(KeyWrite::Delete)
        );
    }

    #[test]
    fn clearing_an_environment_key_leaves_the_keyring_alone() {
        // What was shown came from the environment; the keyring slot behind it
        // was never shown, so it is not the user's to clear from here.
        assert_eq!(key_write("env-key", "", KeySource::Environment), None);
    }

    #[test]
    fn a_typed_key_is_stored_whatever_was_there() {
        for source in [
            KeySource::Environment,
            KeySource::Keyring,
            KeySource::Absent,
            KeySource::Unreadable,
        ] {
            let base = if source == KeySource::Absent || source == KeySource::Unreadable {
                ""
            } else {
                "old"
            };
            assert_eq!(
                key_write(base, "new", source),
                Some(KeyWrite::Set("new".into())),
                "{source:?}"
            );
        }
    }

    #[test]
    fn a_whitespace_only_edit_is_a_clear() {
        assert_eq!(
            key_write("stored", "  ", KeySource::Keyring),
            Some(KeyWrite::Delete)
        );
        assert_eq!(key_write("", "  ", KeySource::Absent), None);
    }
}
