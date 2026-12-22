// ChatExporter, Rust port. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! ChatExporter without a Discord client in it: what to export, how to read it, and how the files look.
//!
//! A client plugs in with four traits: [`source::Source`] (messages and files), [`source::Progress`] (progress and
//! cancel), [`storage::Storage`] (where files go) and [`time::Clock`] (now, and the time zone). This crate itself
//! never opens a connection or a file, has no clock and starts no threads, so it also runs as WebAssembly.
//! Clients that must not block have the same as async traits in [`engine`].

pub mod context;
pub mod date_range;
pub mod download;
pub mod engine;
pub mod export;
pub mod fetch;
pub mod fetch_server;
pub mod file_types;
pub mod html;
mod html_message;
pub mod json;
pub mod links;
pub mod markdown;
pub mod marks;
pub mod memory;
pub mod model;
pub mod names;
pub mod request;
pub mod select;
pub mod server_mark;
pub mod source;
pub mod storage;
pub mod text;
pub mod time;
pub mod txt;
pub mod zip_writer;
