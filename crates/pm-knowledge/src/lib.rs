//! Polymind knowledge layer: memory, knowledge library (RAG with `[K1]` citations) and
//! project instruction files. See the crate README for engine/desktop wiring.

pub mod embed;
pub mod extract;
pub mod instructions;
pub mod store;
pub mod text;
pub mod tools;
pub mod types;

pub use embed::{Embedder, OpenAiEmbedder};
pub use instructions::{load_project_instructions, InstructionOptions, InstructionSource, ProjectInstructions};
pub use store::{format_context, KnowledgeStore};
pub use tools::{knowledge_tools, KnowledgeScope};
pub use types::*;
