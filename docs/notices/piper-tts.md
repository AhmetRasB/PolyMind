# Piper TTS (not bundled, no catalog entry)

Checked 2026-12-21 for a local Turkish voice.

- Engine: the maintained Piper is `OHF-Voice/piper1-gpl`, licensed GPL-3.0. The old `rhasspy/piper` (MIT) is archived.
  Linking or bundling the GPL engine into Polymind is not allowed; a separate server the user installs would only be
  detected over HTTP.
- Turkish voices: `rhasspy/piper-voices` has only `tr_TR-dfki-medium`. Its model card gives the dataset licence as
  CC BY-NC-SA 4.0 (non-commercial, share-alike). A `tr_TR-fettah` voice does not exist in that repository.
- Result: the voice licence is non-commercial, so Polymind does not list or recommend Piper. No `local/piper` entry.
  Turkish local speech is covered by the system voice (browser SpeechSynthesis); server voices by Gemini TTS.
- Kokoro (Apache-2.0) has no Turkish; its catalog entries list their languages and rank last for Turkish.
- whisper.cpp and the OpenAI Whisper weights are MIT: shown as a copy-and-run install guide, never installed by Polymind.
