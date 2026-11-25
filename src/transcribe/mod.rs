// The **Transcriber**: samples in, text out, and which **Provider** produced
// it. `build` is the one place a Transcriber is made — Provider selection, key
// loading, **Vocabulary hint** baking and **Fallback** wrapping all happen
// there, so neither the tray app nor a **Transcription run** deals with any of
// them directly.

mod elevenlabs;
#[cfg(test)]
mod live;
mod mistral;
mod openai_compat;
mod parakeet;
pub mod parakeet_download;
mod reson8;
mod upload;
pub mod vocabulary;

use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::config::{Config, Provider};
use crate::secrets::{self, KeySlot, KeySource};
use upload::{Request, Upload};

/// Request timeout for cloud transcribers when they're the only option:
/// generous, since waiting beats losing the dictation.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Tighter timeout used when a local fallback is standing by — no point
/// hanging on a dead network for a minute when Parakeet can serve the
/// transcript in a couple of seconds.
const FALLBACK_PRIMARY_TIMEOUT: Duration = Duration::from_secs(15);

pub trait Transcriber: Send + Sync + 'static {
    /// 16 kHz mono f32 PCM in [-1.0, 1.0].
    fn transcribe(&self, samples: &[f32]) -> Result<String>;
    fn provider(&self) -> Provider;

    /// Transcribe and report which provider actually produced the text.
    /// Trivially `provider()` for plain providers; wrappers that route between
    /// providers override it so attribution travels with the result instead
    /// of through shared state (which races between concurrent dictations).
    fn transcribe_attributed(&self, samples: &[f32]) -> Result<(String, Provider)> {
        self.transcribe(samples).map(|text| (text, self.provider()))
    }

    /// Release any heavy resident state (e.g. an on-device model held in RAM)
    /// if it has gone unused for at least `timeout`. Called periodically by the
    /// model reaper thread. Default: no-op — cloud providers hold nothing
    /// resident.
    fn unload_if_idle(&self, _timeout: std::time::Duration) {}
}

/// Why `build` has no Transcriber to give.
#[derive(Debug)]
pub enum BuildError {
    /// The configured Provider takes a key, and none is stored.
    NoKey(Provider),
    /// The keyring failed to hand the Provider's key over — not the same as
    /// there being none.
    KeyringUnreadable(Provider),
    /// Local Parakeet is configured, and its model isn't downloaded.
    ModelMissing,
    /// The HTTP client could not be built.
    Client(anyhow::Error),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::NoKey(p) => {
                write!(f, "no {} API key — add one in Draft's settings", p.label())
            }
            BuildError::KeyringUnreadable(p) => write!(
                f,
                "the {} API key could not be read from the Windows Credential Manager",
                p.label()
            ),
            BuildError::ModelMissing => write!(
                f,
                "the {} model is not downloaded — open Draft's settings and click \
                 'Download model'",
                parakeet_download::MODEL_NAME
            ),
            BuildError::Client(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for BuildError {}

/// Reliability wrapper (issue #7): try the configured cloud provider, and on
/// any error — network down, timeout, 5xx — transcribe locally with Parakeet
/// instead, so a connectivity blip degrades quality instead of losing words.
struct Fallback {
    primary: Arc<dyn Transcriber>,
    fallback: Arc<dyn Transcriber>,
}

impl Transcriber for Fallback {
    fn provider(&self) -> Provider {
        self.primary.provider()
    }

    fn transcribe(&self, samples: &[f32]) -> Result<String> {
        self.transcribe_attributed(samples).map(|(text, _)| text)
    }

    /// Attribution rides with the result, so history records the provider
    /// that actually produced each transcript — a degraded fallback result
    /// shouldn't be mistaken for the primary provider's quality, and two
    /// concurrent dictations can't mislabel each other.
    fn transcribe_attributed(&self, samples: &[f32]) -> Result<(String, Provider)> {
        match self.primary.transcribe(samples) {
            Ok(text) => Ok((text, self.primary.provider())),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    primary = self.primary.provider().id(),
                    fallback = self.fallback.provider().id(),
                    "primary transcription failed; falling back to local"
                );
                self.fallback
                    .transcribe(samples)
                    .map(|text| (text, self.fallback.provider()))
            }
        }
    }

    fn unload_if_idle(&self, timeout: Duration) {
        self.primary.unload_if_idle(timeout);
        self.fallback.unload_if_idle(timeout);
    }
}

/// The configured Provider's Transcriber, wrapped in a local **Fallback**
/// when the user asked for one and the model is there to serve it.
pub fn build(cfg: &Config) -> Result<Arc<dyn Transcriber>, BuildError> {
    let fallback_dir = (cfg.fallback_to_local && cfg.provider != Provider::LocalParakeet)
        .then(parakeet_download::installed_dir)
        .flatten();
    let timeout = if fallback_dir.is_some() {
        FALLBACK_PRIMARY_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    };
    let primary = build_primary(cfg, timeout)?;
    Ok(match fallback_dir {
        Some(dir) => Arc::new(Fallback {
            primary,
            fallback: local_parakeet(dir),
        }),
        None => primary,
    })
}

fn local_parakeet(dir: PathBuf) -> Arc<dyn Transcriber> {
    Arc::new(parakeet::ParakeetTranscriber::new(&dir))
}

fn build_primary(cfg: &Config, timeout: Duration) -> Result<Arc<dyn Transcriber>, BuildError> {
    let provider = cfg.provider;
    let Some(request) = request(cfg) else {
        let dir = parakeet_download::installed_dir().ok_or(BuildError::ModelMissing)?;
        return Ok(local_parakeet(dir));
    };
    let key = match KeySlot::of(provider).map(secrets::load_key_with_source) {
        Some((Some(key), _)) => key,
        Some((None, KeySource::Unreadable)) => return Err(BuildError::KeyringUnreadable(provider)),
        _ => return Err(BuildError::NoKey(provider)),
    };
    let client = crate::http::client(timeout).map_err(BuildError::Client)?;
    Ok(Arc::new(Upload::new(provider, request, key, client)))
}

/// What the configured keyed Provider sends beside the audio; `None` for
/// local Parakeet.
fn request(cfg: &Config) -> Option<Request> {
    // Normalised once and baked in at construction, so no downstream caller
    // can forget to pass it and silently disable biasing.
    let terms = vocabulary::hint_terms(&cfg.vocabulary);
    Some(match cfg.provider {
        Provider::LocalParakeet => return None,
        Provider::Mistral => mistral::request(&terms),
        Provider::Reson8 => reson8::request(&terms, cfg.remove_fillers),
        Provider::Groq => openai_compat::groq(&terms),
        Provider::Openai => openai_compat::openai(&terms),
        Provider::Elevenlabs => elevenlabs::request(&terms),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::sync::Mutex;

    /// Scripted stub Transcriber: pops results off a queue in call order and
    /// reports a fixed Provider, so `Fallback`'s routing and attribution can
    /// be driven deterministically without a network or a real model.
    struct StubTranscriber {
        provider: Provider,
        results: Mutex<std::collections::VecDeque<Result<String>>>,
    }

    impl StubTranscriber {
        fn new(provider: Provider, results: Vec<Result<String>>) -> Arc<Self> {
            Arc::new(Self {
                provider,
                results: Mutex::new(results.into_iter().collect()),
            })
        }
    }

    impl Transcriber for StubTranscriber {
        fn transcribe(&self, _samples: &[f32]) -> Result<String> {
            self.results
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(anyhow!("stub exhausted")))
        }

        fn provider(&self) -> Provider {
            self.provider
        }
    }

    /// One Provider, one model, chosen by Draft: a keyed Provider that sends no
    /// model gets whatever the vendor defaults to, as Reson8 did (Resonant-1).
    #[test]
    fn every_keyed_provider_names_its_model() {
        for provider in Provider::ALL {
            let cfg = Config {
                provider,
                ..Config::default()
            };
            let Some(request) = request(&cfg) else {
                continue;
            };
            let mut fields = request
                .query
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>();
            if let upload::Body::Form {
                before_audio,
                after_audio,
            } = &request.body
            {
                fields.extend(
                    before_audio
                        .iter()
                        .chain(after_audio)
                        .map(|(name, _)| *name),
                );
            }
            assert!(
                fields.iter().any(|f| matches!(*f, "model" | "model_id")),
                "{} sends no model: {fields:?}",
                provider.label()
            );
        }
    }

    #[test]
    fn fallback_uses_primary_on_success() {
        let t = Fallback {
            primary: StubTranscriber::new(Provider::Mistral, vec![Ok("hello".into())]),
            // Fallback would return different text; it must not be consulted.
            fallback: StubTranscriber::new(Provider::LocalParakeet, vec![Ok("degraded".into())]),
        };
        let (text, provider) = t.transcribe_attributed(&[]).unwrap();
        assert_eq!(text, "hello");
        assert_eq!(provider, Provider::Mistral);
    }

    #[test]
    fn fallback_uses_fallback_on_primary_error() {
        let t = Fallback {
            primary: StubTranscriber::new(Provider::Mistral, vec![Err(anyhow!("network down"))]),
            fallback: StubTranscriber::new(Provider::LocalParakeet, vec![Ok("local text".into())]),
        };
        let (text, provider) = t.transcribe_attributed(&[]).unwrap();
        assert_eq!(text, "local text");
        assert_eq!(provider, Provider::LocalParakeet);
    }
}
