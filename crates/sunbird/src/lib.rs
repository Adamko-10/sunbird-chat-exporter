// ChatExporter for Sunbird. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! ChatExporter as a plugin for Sunbird, a mod for Discord's new desktop app.
//!
//! Everything but [`plugin`] is plain Rust and runs in normal tests: it only knows Sunbird through [`host::Host`].
//! `plugin` connects it with Sunbird's own interface and is only built as WebAssembly.

pub mod answers;
pub mod command;
pub mod discord;
pub mod host;
#[cfg(target_arch = "wasm32")]
mod plugin;
pub mod progress;
pub mod remembered;
pub mod rows;
pub mod run;
pub mod saving;

/// (the settings page's macro looks for Sunbird's interface here)
#[cfg(target_arch = "wasm32")]
use plugin::sunbird;
