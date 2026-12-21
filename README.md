# ChatExporter in Rust (the part without a client)

The first piece of a Rust version of [ChatExporter](https://github.com/Adamko-10/vencord-chat-exporter): everything
that doesn't depend on a Discord client. Reading typed options, choosing messages, writing TXT, HTML and JSON, zipping
the files, and remembering where the last export ended. The TypeScript plugin's README describes how all of it behaves.

**This is not a plugin yet.** It can't reach Discord by itself: no network code, no tokens, no login. A client mod or a
tool has to hand it the messages.

## Two crates

| crate | what | depends on |
|---|---|---|
| `crates/core` | all of the logic. No files, clock, threads or network, so it also builds as WebAssembly | serde, serde_json, unicode-normalization |
| `crates/desktop` | the computer's clock and time zone, and saving into a folder | core, chrono |

A client implements up to four traits:

| trait | what it gives |
|---|---|
| `source::Source` (with `source::Names`) | pages of messages, uploaded files, channel lists, names for ids |
| `source::Progress` | shows progress and notes, and says when the user cancelled |
| `storage::Storage` | where files go (`MemoryStorage` and the desktop crate's `Folder` exist) |
| `time::Clock` | now, and the time zone (the desktop crate's `SystemClock` exists) |

Then `Request::resolve` turns typed options into an export, and `Exporter::chat` or `Exporter::server` runs it.
All calls wait for their answer (no async).

`MemorySource` is a made-up Discord in memory for tests. PORT-MAP.md says where every part of the original went, and
lists the bugs found in it.

## What was checked

With Rust 1.100 on Windows, 2026-12-21:

- `cargo test`: 25 tests pass. `cargo clippy --all-targets -- -D warnings` is clean.
- The core builds for `wasm32-unknown-unknown`. It was **not run** as WebAssembly.
- **Nothing here has ever run inside a Discord client or on real chats.**

### Fixtures

`fixtures/` holds the answers of the *original* plugin, and the Rust tests must give the same ones. The original's code
runs in Node with pretend Vencord, Discord and Electron parts around it, on an invented server with invented people:

- 58 whole exports (`/exportchat` with all kinds of options): same notes, same 67 files byte for byte, zips included,
  and the same remembered "last export"
- 2,524 texts through the formatting, 1,750 typed dates, 707 texts with links, 716 file names, and zips split into parts

To make them again (needs Node, the original next to this folder, and VS Code, whose TypeScript copy is used):

```
node tools/make-fixtures.js
```

Checked only by tests of its own, as the fixtures can't show it: cancelling, broken and repeated downloads, full
drives, links to other sites. The 2 GB limit was tested with small numbers, never with a real 2 GB zip.

### Different from the original on purpose

- A cancelled export isn't remembered as the "last export" (the original then skips messages for good).
- Long file names are the same in the export and in the zip.
- Dates are written in American or British English only. The original follows the system's language.
- Two kinds of nonsense input get an explanation instead of an error (PORT-MAP.md, 6 and 7).

## Not there yet

Anything a user sees: the command, right-click items, the settings page, the progress bar, "Save as", opening the
folder. Also saving the marks for `since_last`, and the free-space check on a real drive (`Folder` doesn't measure it,
so exports don't stop before the drive is full).

## Credits and license

Made by [Adamko-10](https://github.com/Adamko-10), written together with Claude (Anthropic's AI).
GPL-3.0-or-later, like the original. Only export chats you may read, and keep other people's messages private.
