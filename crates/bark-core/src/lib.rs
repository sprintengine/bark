//! Bark's text pipeline: everything that turns what a speech model heard into
//! the text that is typed, except running the models.
//!
//! The library is pure. It reads no settings, files, clock or network, and it
//! starts no processes. The desktop app, the Rust host and (through
//! `bark-core-ffi`) the Mac app call it for every text step, so each step
//! exists once. The callers run the speech and polish models; this library
//! builds the polish model's input and checks what it returns.
//!
//! The one exception is the cleanup tagger's model runtime
//! (`tagger::OnnxTagger`), behind the `tagger` feature, which reads a model
//! directory and runs ONNX Runtime. The pipeline itself only takes a
//! `tagger::WordTagger`, so it stays pure.

pub mod app_categories;
pub mod corrections;
pub mod cursor;
pub mod dictionary_match;
pub mod layout;
mod lexicon;
pub mod note_edit;
pub mod phantom;
pub mod pipeline;
pub mod polish;
pub mod polish_input;
pub mod spoken_forms;
pub mod style;
pub mod tagger;
mod text;
pub mod transcript_cleanup;
pub mod vocabulary;
mod word_class;
