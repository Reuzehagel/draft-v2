---
status: accepted
---

# Cleanup puts a chat model on the dictation path, opt-in and never at the cost of a dictation

Until now the dictation pipeline was deterministic and instant by design: LLM work lived only in push-to-command "so the dictation fast path never waits on a model" (`src/postprocess/mod.rs`), and cleanup was meant to be the user's visible **Replacements**, with every Provider's own word-tidying switch pinned off. Rules can't fix punctuation, capitalisation or filler words, and per-app behaviour built from rules alone is worth little, so **Cleanup** adds an optional chat-model stage after the Replacements and Voice commands. It is off by default and built so that turning it on can only ever cost latency, never a dictation.

## What holds it to that

- **It never fails a dictation.** A request over 3 s, an error, an empty result, or one more than 1.5 times the input's length (the model answered instead of tidying) pastes the rule-processed text, logged, and the **Outcome** is still `Delivered`.
- **Draft's instruction is fixed.** It says to tidy without changing the words and never to answer; the user can only append a line. The fixed part is the guard against a dictated "write an email to…" coming back as an email.
- **History keeps the user's words.** When Cleanup changed the text, the entry records the pre-Cleanup text beside what was pasted, so a bad tidy is recoverable — the recovery path History exists for.
- **It shares push-to-command's Chat backend and model** (ADR 0004): one key, one choice, no second model setting.
- **A Session's only.** A **Transcription run** doesn't get it: the chat code lives in the app binary, and a ten-minute file is no cleanup prompt.

## Consequences

- A dictation with Cleanup on leaves the machine even when the **Provider** is local Parakeet. The setting has to say so.
- Provider-side tidying stays pinned off: the one tidy Draft does is its own, opt-in and recoverable.
