//! perch: a three-line glance of a seedbox ("the box"), the paths to it from
//! this device, and this device, printed once with an exit code, or kept on
//! a screen that reads again on its own (`--watch`).
//!
//! Layers, each talking only to the one below:
//!
//! ```text
//! main ─▶ screen::shell ─▶ screen::state (no I/O) ─▶ screen::view ─▶ render
//!     │         │
//!     │         ├─▶ glance · action ─▶ source::{seedbox, tunnel, downloads,
//!     │         │                         feeds, device, reach} ─▶ runner
//!     │         └─▶ source::panel
//!     ├─▶ glance
//!     └─▶ render (glance → lines)
//! ```

pub mod action;
pub mod config;
pub mod glance;
pub mod render;
pub mod runner;
pub mod screen;
pub mod source;
mod text;
