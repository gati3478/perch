//! perch: a three-line glance of a seedbox ("the box"), the paths to it from
//! this device, and this device, printed once with an exit code.
//!
//! Layers, each talking only to the one below:
//!
//! ```text
//! main ─▶ glance ─▶ source::{seedbox, tunnel, downloads, feeds, device} ─▶ runner
//!     └─▶ render (glance → lines)
//! ```

pub mod config;
pub mod glance;
pub mod render;
pub mod runner;
pub mod source;
mod text;
