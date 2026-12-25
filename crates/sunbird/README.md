# ChatExporter for Sunbird

Saves a whole Discord chat, or every channel of a server, to a file, with a `.zip` of the pictures, videos and files people sent.
A new plugin for **Sunbird**, a mod for Discord's new desktop app.

> **New, and barely tried.** In the real Discord it has exported one chat so far (about 37,000 lines and 300 files, 2026-12-24). Everything else, whole servers
> above all, was only tested in Sunbird's own plugin engine with a made-up Discord. What that leaves open is listed under
> [What hasn't been tried](#what-hasnt-been-tried). Try a small chat first.

> **Against Discord's rules.** Client mods, and reading chats automatically with your account, are against Discord's Terms of Service.
> The plugin only reads what you can see anyway, slowly and one request at a time. Using it is still at your own risk.

## Using it

**Right-click** a channel, a group, a person you have a DM with, or a server:

- **Export chat** / **Export all channels**
- once you've exported it before, the row opens to **Everything** and **New since 3 Oct, 17:17**
- while it runs, the row is **Cancel export**

The first time after a start the row on a person can be missing, as the plugin only then asks who you have DMs with. Close the menu and right-click
again, or type `/exportchat` in the DM. (A DM opened in the last 10 minutes can be missing too.)

**Type `/exportchat`** in any chat, thread or forum post. (Sunbird has no menu rows on threads, so there it's the only way.)
Type it again to cancel.

| option | what it does |
|---|---|
| `from`, `to` | dates: `2026-09-15`, `15.09.2026`, `15 sep`, `yesterday`, `7d` (7 days ago) or a message link. The list above the chat bar shows how a date is understood. |
| `since_last` | only what's new since your last export here |
| `user`, `user2` ... `user5` | only these people's messages |
| `channels` | `all channels in this server`: every channel and thread you can read, in one file |
| `links` | only the links people posted |
| `only_files` | only the files: a list and the zip, no chat |
| `files` | `False` = no zip |
| `file_types` | only these files: `png, mp4`, or `images`, `videos`, `audio`, `documents`, `archives` |
| `message_links` | a link to every message |
| `format` | `txt`, `html` or `json` |

All of them work together. The few that can't say so.

**While it runs**, a small panel above your name shows how far it is, with **Cancel**. At the end it says what was saved, with
**Open folder** and **Details** (everything the export had to say, such as channels it couldn't read). When something is missing it says so and stays
open, otherwise it closes after a minute. One export runs at a time.

**Where the files go:** into Sunbird's `exports` folder, a new folder for each export. It opens at the end. Or set *Where to save* to
*Ask every time*: then a Save window comes as soon as the first messages are there, and a second one for the zip.

The `exports` folder is in **Discord's data folder**, not in Sunbird's own (`%LOCALAPPDATA%\Sunbird`). On Windows, paste one of these into Explorer:

- `%LOCALAPPDATA%\DiscordPhoenix\sunbird\exports`, if Sunbird installed Discord for you
- `%LOCALAPPDATA%\Discord-PhoenixData\sunbird\exports` or `%LOCALAPPDATA%\Discord\phoenix\sunbird\exports`, if it's Discord's own install (with
  `DiscordPTB` or `DiscordCanary` instead of `Discord` for those)

The folders in it are called `chat-exporter-` and a long number; the highest number is the newest. **Move exports you want to keep to a folder of your own**,
and delete the others there: they hold private chats, and nothing deletes them by itself.

**Settings** (Settings > Sunbird > ChatExporter): format, save files, where to save, open folder, max messages, delay between requests, pictures
in HTML, skip duplicate files, message links, and how dates are written.

## What it asks for, and why

| Sunbird says | why |
|---|---|
| **Discord API reads** (read anything as you) | To read the chats you export. It asks Discord for something only when you start an export, and when you right-click a person, for the list of your DMs (at most every 10 minutes; once a minute while that fails). |
| **Web requests** (any host) | To download the files people sent, only from Discord's own file servers (`cdn.discordapp.com`, `cdn.discord.com`, `media.discordapp.net`). Every other address is refused in the plugin. |
| **Save files** (new files in its exports folder) | To save the export. It can only make new files. It can't read, change or delete anything on your PC. |

It doesn't ask for anything else: it can't send or change anything on Discord, and never sees your password or login token.
Nothing goes anywhere but onto your drive.

**An HTML export loads things from the internet when you open it:** profile pictures and server emojis always, and pictures and videos if *Pictures in
HTML* is on. All of them come from Discord's servers, never from others: a picture that Discord has no copy of is a link. TXT and JSON load nothing.

## Installing it from the file

1. You need Discord's new desktop app with Sunbird 0.8.7 or newer (sunbird.tools).
2. In Discord: **Settings > Sunbird > Plugins > Install from File** (or **+ File**), and pick `chat-exporter.wasm`. Keep the file's name.
3. **Sunbird doesn't ask anything then: the plugin is on at once**, with everything in the table above. A pop-up says "Installed chat-exporter". Its page
   lists what it reaches, has its settings, and turns it off. It does nothing until you start an export or right-click a person.

To update, do the same with the new file; `since_last` keeps what it remembers. To remove it, uninstall it on its page there. Your exports stay,
and so does what `since_last` remembers: the names of exported chats and people, times and numbers, no messages. To remove that too, delete
`chat-exporter.json` in the `storage` folder next to `exports` (while Discord is closed).

## Good to know

- **Discord has to stay open.** An export is only written once all messages are read. If you close Discord, or turn the plugin off, before
  that, what was read is gone. The next start tells you.
- **Cancel** saves what's there so far. What that means for `since_last` is [below](#what-since_last-remembers).
- **Discord doesn't answer, or only with errors:** it tries for about 7 minutes, then saves what it has of a chat. The same when you lose access to the
  chat meanwhile. In a server, a channel that fails is left out and named.
- **No connection while files come:** after three files it waits about 6 minutes, then leaves out the rest and lists them.
- **Several accounts:** requests go out as the account in front. If you switch during an export, it waits until you switch back. Each account
  has its own `since_last`.
- **How long:** 100 messages per request with a pause in between, so about an hour for 500,000 messages. (Discord may ask to slow down.)
- **Very big chats:** a plugin can use 4 GB of memory at most, and a message takes about 1 KB, or 2 KB for JSON. So one export holds about 2 million
  messages, or 1 million as JSON. When it gets there it saves the newest ones, and Details says which `to` date gets you the older ones. Discord only
  gets the memory back when the plugin or Discord restarts.
- **Drive full:** Sunbird can't tell how much space is left. The panel shows how big the files are together before it gets them. If the drive
  fills up, the messages are already saved, and an unfinished zip stays there for you to delete.
- **Links to files** in an export stop working after about a day. The zip has the files themselves. (If a link runs out before the file is downloaded,
  because the PC slept for example, the plugin asks Discord for a new one.)
- **Dates** are in American or British English, as you set it. Sunbird doesn't tell plugins which language you use.
- **Exports hold other people's messages.** Keep them private.

## What since_last remembers

- **Stopped while reading messages** (you cancelled, no connection, memory full): that export doesn't count as your last one, so the next `since_last`
  skips nothing.
- **Stopped while files were downloading, or some files failed:** a normal export does count, because all its messages are saved. **The missing files don't
  come with `since_last`.** To get them, export *Everything* again. `only_files` exports, and `links` with `files: True`, only count once their files are
  there too (files that are gone from Discord don't matter).
- **Whole servers:** channels and threads you couldn't open, or that couldn't be read or listed, are caught up on once that works again. After you get
  access to a channel, that can be everything in it.
- **Dates and *Max messages*:** these exports count too, so older messages they left out don't come with `since_last`.
- **`file_types`:** `only_files` exports with `file_types` have their own "last export" for those types.
- **Private threads** in a server: the ones you're in, while they're active. One that gets archived is still caught up on once; older archived ones are left
  out.

## What hasn't been tried

One export of a direct message worked in the real Discord: the menu row, the panel and the zip were fine. Still open:

- whether Discord gives normal accounts its list of **active threads** channel by channel. If not, the panel says so at the end, and active threads are
  missing from exports of a whole server (`/exportchat` inside the thread still works).
- whether Discord tells **which channels you can read**. If not, each one is just tried.
- whether its file servers hand out **files in pieces**. If not, files over 64 MB are left out and listed.
- **servers, groups, threads and forums**, and most of the options, in the real app
- what happens when the **memory really is full** in Discord. The test for it (`bash build.sh full-memory`) needs 5 GB of free memory.
- how it gets along with an update of Discord or Sunbird. Sunbird is young and changes every week.
- Mac and Linux. (It should work there, but was only built and run on Windows.)

## For developers

- `src/plugin.rs` is the only part that knows Sunbird's interface; everything else runs in normal tests (`cargo test`).
- `bash build.sh` builds the plugin, packs it, and runs it in **Sunbird's own runtime** with a made-up Discord behind it (`test-host/`). The first
  time takes about 20 minutes. `bash build.sh all` adds the tests with 300,000 messages. `bash build.sh full-memory` fills the plugin's 4 GB.
- `bash licenses.sh` writes `THIRD-PARTY-LICENSES.txt` again, after an update of `Cargo.lock`.
- `test-host/sunbird-harness` builds Sunbird's own harness, which checks that the plugin starts, takes everything back when it's turned
  off, and starts again.
- Needed: Rust 1.100 (stable is enough) with the target `wasm32-unknown-unknown`, and Sunbird's source, v0.8.7, in `sunbird-ref/src` next to this
  repository's folder.
- Sunbird's own packer shrinks plugins with `wasm-opt`. That step is left out here, so the file is bigger than it has to be.

## Licenses

ChatExporter is **GPL-3.0-or-later**, this plugin's own source included.

The plugin is built with Sunbird's SDK, which is under the **EUPL 1.2**. The EUPL allows passing on a work made of both under one of the licenses it
names as compatible (its article 5 and appendix), and GPL version 3 is one of them. So the finished file `chat-exporter.wasm`, which has parts of the SDK
in it, is passed on under **GPL version 3**. Sunbird's SDK on its own stays under the EUPL: copyright its authors,
[github.com/sunbird-tools](https://github.com/sunbird-tools), with the text of the license in `SUNBIRD-SDK-LICENSE.txt`. No code of Sunbird's own plugins
is used. The smaller Rust packages in it (serde, talc, wit-bindgen and others) are under MIT, Unicode and similar licenses, which fit the GPL version 3. Their
notices are in `THIRD-PARTY-LICENSES.txt`.
(That's our reading of the licenses, not a lawyer's.) Whoever passes the file on has to offer this source with it, and put `LICENSE`,
`SUNBIRD-SDK-LICENSE.txt` and `THIRD-PARTY-LICENSES.txt` next to it.

Made by [Adamko-10](https://github.com/Adamko-10), written together with Claude (Anthropic's AI). Not made or checked by Discord or by Sunbird's authors.
