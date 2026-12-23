# ChatExporter in Rust

A Rust version of [ChatExporter](https://github.com/Adamko-10/vencord-chat-exporter), in two parts:

- **The core**: everything that doesn't depend on a Discord client. Reading typed options, choosing messages, writing TXT,
  HTML and JSON, zipping the files, and remembering where the last export ended. The TypeScript plugin's README describes
  how all of it behaves. It can't reach Discord by itself: no network code, no tokens, no login. A client mod or a tool has
  to hand it the messages.
- **A plugin for [Sunbird](crates/sunbird/README.md)**, a mod for Discord's new desktop app, built on that core. If you
  just want to use it, read its README. It was never tried in the real Discord yet.

## The crates

| crate | what | depends on |
|---|---|---|
| `crates/core` | all of the logic. No files, clock, threads or network, so it also builds as WebAssembly | serde, serde_json, unicode-normalization |
| `crates/desktop` | the computer's clock and time zone, and saving into a folder | core, chrono |
| `crates/sunbird` | the plugin, and a host to test it in. A workspace of its own, as it needs Sunbird's source | core, Sunbird's SDK |

A client implements up to four traits:

| trait | what it gives |
|---|---|
| `source::Source` (with `source::Names`) | pages of messages, uploaded files, channel lists, names for ids |
| `source::Progress` | shows progress and notes, and says when the user cancelled |
| `storage::Storage` | where files go (`MemoryStorage` and the desktop crate's `Folder` exist) |
| `time::Clock` | now, and the time zone (the desktop crate's `SystemClock` exists) |

Then `Request::resolve` turns typed options into an export, and `Exporter::chat` or `Exporter::server` runs it.
All calls wait for their answer.

A client that must not block, like Sunbird, implements the same as async traits instead (`engine::AsyncSource`,
`engine::AsyncStorage`) and uses `AsyncExporter`. The export itself is only written once, as async code; the simple traits
sit on top of it. The async side can also get files in pieces, write zips strictly front to back (for storages that can only
add to a file), list active threads channel by channel, ask where to save while it's reading, and let others have a turn
after every message.

`MemorySource` is a made-up Discord in memory for tests. PORT-MAP.md says where every part of the original went, and
lists the bugs found in it.

## What was checked

> **Changed since then, on 2026-12-23, without compiling:** the fixes after two reviews, and 15 new tests for them. They still
> have to be built and run.

With Rust 1.100 on Windows, 2026-12-22:

- `cargo test`: 55 tests pass. `cargo clippy --all-targets -- -D warnings` is clean.
- As WebAssembly the core ran inside the Sunbird plugin, in Sunbird's own runtime with a made-up Discord.
- **Nothing here has ever run inside a Discord client or on real chats.**

### Fixtures

`fixtures/` holds the answers of the *original* plugin, and the Rust tests must give the same ones. The original's code
runs in Node with pretend Vencord, Discord and Electron parts around it, on an invented server with invented people:

- 67 whole exports (`/exportchat` with all kinds of options): same notes, same 76 files byte for byte, zips included,
  and the same remembered "last export". The only exception: four links and two embedded pictures in the HTML files,
  corrected on purpose. The test has them as a list (`CORRECTED_LINKS`).
- 2,524 texts through the formatting (480 of them with links corrected on purpose, see below), 1,750 typed dates,
  707 texts with links, 716 file names, and zips split into parts

Every whole export runs a second time through the async side, with answers that come late and a storage that can only add
to files. The same files have to come out, byte for byte.

They come from the plugin with the `since_last` fix: commit a07ca45, branch `fable/no-skipped-messages`. To make them again
(needs Node, and VS Code, whose TypeScript copy is used; without `CHAT_EXPORTER_TS` it takes the plugin in
`../vencord-chat-exporter`, which must have the fix):

```
CHAT_EXPORTER_TS=<plugin folder> node tools/make-fixtures.js
```

### Nothing gets skipped

`crates/core/tests/skips.rs` exports a made-up server again and again while things go wrong: cancelled exports, channels and
thread lists that don't load, closed channels, archived and deleted threads, new messages during an export, a wrong clock.
After one more undisturbed export every message must be in some file, and the next one must have nothing new. It runs 300
random histories each time (`SKIP_RUNS=2000 cargo test --test skips` for more; 2,000 were run without a loss), and 300 more
with active threads listed channel by channel (1,500 were run without a loss).
What an export remembers for this, and the known limits, are in PORT-MAP.md.

`tools/skip-tests.js` does the same with the plugin's own code: `CHAT_EXPORTER_TS=<plugin folder> node tools/skip-tests.js 300`.

Checked only by tests of its own, as the fixtures can't show it: cancelling, places that fail for a while, broken and repeated
downloads, full drives, links to other sites. The 2 GB limit was tested with small numbers, never with a real 2 GB zip.

### Different from the original on purpose

- **Links in HTML are whole and can be clicked.** In the original, `<https://...>` takes the `>` into the address, a link in
  `**bold**` isn't clickable, and `__` or `*` inside an address cuts it in two. The full stop, quote or bracket after a link
  isn't part of it either. A test allows a different answer only where the original has one of these faults.
- Fields in a saved "last export" that this version doesn't know are kept.
- Long file names are the same in the export and in the zip.
- Dates are written in American or British English only. The original follows the system's language.
- Two kinds of nonsense input get an explanation instead of an error (PORT-MAP.md, 6 and 7).
- When Discord gives no more messages (no connection, only errors, no access anymore), a client can choose to save what was
  read so far (`Settings::keep_partial`). It isn't remembered as finished. Without it, everything read is thrown away, as in
  the original.
- Embedded pictures and videos in HTML are only loaded from Discord's copy, and not at all with "Embed images" off. The
  original also loads them from the servers they came from.
- A link to a file that has run out isn't taken for a deleted file: the message is asked for a new one.
- When nothing can be reached during the downloads, the export waits once for about 6 minutes and then stops them.

## Not there yet

The desktop crate's free-space check: `Folder` doesn't measure the drive, so its exports don't stop before it's full. What
the Sunbird plugin can't do, or nobody has tried, is in its README.

## Credits and license

Made by [Adamko-10](https://github.com/Adamko-10), written together with Claude (Anthropic's AI).
GPL-3.0-or-later, like the original. (What that means together with Sunbird's SDK is in the plugin's README.) Only export chats you may read, and keep other people's messages private.
