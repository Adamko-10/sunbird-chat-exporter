# ChatExporter for Sunbird

Saves a whole Discord chat, or every channel of a server, to a file, with a `.zip` of the pictures, videos and files people sent.
It's the plugin [ChatExporter](https://github.com/Adamko-10/vencord-chat-exporter), made new for **Sunbird**, a mod for Discord's new desktop app.

> **Not tried in Discord yet.** It was tested in Sunbird's own plugin engine with a made-up Discord, never with the real one.
> What that leaves open is listed under [What hasn't been tried](#what-hasnt-been-tried). Try a small chat first.

> **Against Discord's rules.** Client mods, and reading chats automatically with your account, are against Discord's Terms of Service.
> The plugin only reads what you can see anyway, slowly and one request at a time. Using it is still at your own risk.

## Using it

**Right-click** a channel, a group, a person you have a DM with, or a server:

- **Export chat** / **Export all channels**
- once you've exported it before, the row opens to **Everything** and **New since 3 Oct, 17:17**
- while it runs, the row is **Cancel export**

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
**Open folder** and **Details** (everything the export had to say, such as channels it couldn't read). One export runs at a time.

**Where the files go:** into Sunbird's `exports` folder, a new folder for each export. It opens at the end. Or set *Where to save* to
*Ask every time*: then a Save window comes as soon as the first messages are there, and a second one for the zip.

**Settings** (Settings > Sunbird > ChatExporter): format, save files, where to save, open folder, max messages, delay between requests, pictures
in HTML, skip duplicate files, message links, and how dates are written.

## What it asks for, and why

| Sunbird says | why |
|---|---|
| **Read anything on Discord as you** | To read the chats you export. It asks Discord for something only when you start an export, and when you right-click a person: once for the list of your DMs. |
| **Web requests to any site** | To download the files people sent, only from Discord's own file servers (`cdn.discordapp.com`, `cdn.discord.com`, `media.discordapp.net`). Every other address is refused in the plugin. |
| **Save files** | To save the export. It can only make new files. It can't read, change or delete anything on your PC. |

It doesn't ask for anything else: it can't send or change anything on Discord, and never sees your password or login token.
Nothing goes anywhere but onto your drive.

## Installing it from the file

1. You need Discord's new desktop app with Sunbird 0.8.7 or newer (sunbird.tools).
2. In Discord: **Settings > Sunbird > Plugins > + File**, and pick `chat-exporter.wasm`. Keep the file's name.
3. Look at what it asks for (the table above) and turn it on.

To update, do the same with the new file; `since_last` keeps what it remembers. To remove it, uninstall it on its page there. Your exports stay.

## Good to know

- **Discord has to stay open.** An export is only written once all messages are read. If you close Discord, or turn the plugin off, before
  that, what was read is gone. The next start tells you.
- **Cancel** saves what was read so far. That doesn't count as your last export, so `since_last` skips nothing.
- **No connection:** it tries for about 7 minutes, then saves what it has. That doesn't count as your last export either.
- **Several accounts:** requests go out as the account in front. If you switch during an export, it waits until you switch back. Each account
  has its own `since_last`.
- **How long:** 100 messages per request with a pause in between, so about an hour for 500,000 messages. (Discord may ask to slow down.)
- **Memory:** about 1 KB per message, 2 KB for JSON. Discord only gets it back when the plugin or Discord restarts.
- **Drive full:** Sunbird can't tell how much space is left. The panel shows how big the files are together before it gets them. If the drive
  fills up, the messages are already saved, and an unfinished zip stays there for you to delete.
- **Links to files** in an export stop working after about a day. The zip has the files themselves.
- **Dates** are in American or British English, as you set it. Sunbird doesn't tell plugins which language you use.
- **Exports hold other people's messages.** Keep them private.

## What hasn't been tried

Only the real Discord can show these:

- whether Discord gives normal accounts its list of **active threads** channel by channel. If not, an export says so, and active threads are
  missing from exports of a whole server (`/exportchat` inside the thread still works).
- whether Discord tells **which channels you can read**. If not, each one is just tried.
- whether its file servers hand out **files in pieces**. If not, files over 64 MB are left out and listed.
- how the panel, the menus and the windows **look**, and whether everything is where Discord's new app expects it
- how it gets along with an update of Discord or Sunbird. Sunbird is young and changes every week.
- Mac and Linux. (It should work there, but was only built and run on Windows.)

## For developers

- `src/plugin.rs` is the only part that knows Sunbird's interface; everything else runs in normal tests (`cargo test`).
- `bash build.sh` builds the plugin, packs it, and runs it in **Sunbird's own runtime** with a made-up Discord behind it (`test-host/`). The first
  time takes about 20 minutes. `bash build.sh all` adds the tests with 300,000 messages.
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
is used. The smaller Rust packages in it (serde, wit-bindgen and others) are under MIT, Apache 2.0 and similar licenses, which fit the GPL version 3.
(That's our reading of the licenses, not a lawyer's.) Whoever passes the file on has to offer this source with it.

Made by [Adamko-10](https://github.com/Adamko-10), written together with Claude (Anthropic's AI). Not made or checked by Discord or by Sunbird's authors.
