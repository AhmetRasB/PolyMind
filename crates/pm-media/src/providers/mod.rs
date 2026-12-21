//! Built-in media providers.

pub mod cloudflare;
pub mod edge;
pub mod elevenlabs;
pub mod gemini;
pub mod huggingface;
pub mod local;
pub mod oai;
pub mod pollinations;
pub mod queue;
pub mod stability;

use std::sync::Arc;

use pm_types::{MediaProvider, SecretStore};

/// All built-in providers, free ones first.
pub fn builtin(secrets: Arc<dyn SecretStore>) -> Vec<Arc<dyn MediaProvider>> {
    use oai::{Flavor, OaiProvider};
    vec![
        Arc::new(pollinations::Pollinations::new(secrets.clone())),
        Arc::new(edge::EdgeTts),
        Arc::new(local::Local::new()),
        Arc::new(huggingface::HuggingFace::new(secrets.clone())),
        Arc::new(cloudflare::Cloudflare::new(secrets.clone())),
        Arc::new(OaiProvider::new(Flavor::Groq, secrets.clone())),
        Arc::new(gemini::Gemini::new(secrets.clone())),
        Arc::new(OaiProvider::new(Flavor::Together, secrets.clone())),
        Arc::new(elevenlabs::ElevenLabs::new(secrets.clone())),
        Arc::new(OaiProvider::new(Flavor::OpenRouter, secrets.clone())),
        Arc::new(OaiProvider::new(Flavor::OpenAi, secrets.clone())),
        Arc::new(OaiProvider::new(Flavor::Xai, secrets.clone())),
        Arc::new(queue::Fal::new(secrets.clone())),
        Arc::new(queue::Replicate::new(secrets.clone())),
        Arc::new(stability::Stability::new(secrets.clone())),
        Arc::new(queue::Runway::new(secrets)),
    ]
}
