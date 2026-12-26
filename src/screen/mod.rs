//! `--watch`: the screen that stays up.
//!
//! ```text
//! shell ─▶ state (no I/O) ─▶ view ─▶ render
//!   │
//!   ├─▶ glance::{read_local, read_net} · action ─▶ source::* ─▶ runner
//!   └─▶ source::panel, read once a second
//! ```

pub mod shell;
mod state;
mod view;
