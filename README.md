# Chat Exporter for Sunbird

A new plugin for **Sunbird**, a mod for Discord's new desktop app. It saves a whole Discord chat, or every channel of a server, to a file on your PC.

- **Right-click** a channel, group, DM or server and pick **Export**, or type `/exportchat`
- **TXT, HTML or JSON**, plus a `.zip` of the pictures, videos and files people sent
- **New since last time:** only what was posted since your last export
- **Filters:** dates, up to five people, only links, only files, certain file types
- A small panel shows how far it is, with **Cancel**

> **New, and barely tried.** In the real Discord it has exported one chat so far (about 37,000 lines and 300 files). Whole servers are only tested with a made-up
> Discord. Try a small chat first, and please [report](../../issues) what goes wrong.

> **Against Discord's rules.** Client mods, and reading chats automatically with your account, are against Discord's Terms of Service. The plugin only reads what
> you can see anyway, slowly and one request at a time. Using it is still at your own risk. **Exports hold other people's messages: keep them private.**

## Install

1. You need Discord's new desktop app with Sunbird 0.8.7 or newer.
2. Download `chat-exporter.wasm` from the [newest release](../../releases/latest). Keep the file's name.
3. In Discord: **Settings > Sunbird > Plugins > Install from File**, and pick the file. It is on at once, and does nothing until you start an export or right-click a person.

It can only read on Discord and make new files in its own exports folder. It can't send, change or delete anything, and never sees your password or login token.
[All options, what it asks for and why, where the files go, and what hasn't been tried](crates/sunbird/README.md)

## For developers

[How it is built and tested](docs/DEVELOPING.md). A core without any Discord code (`crates/core`), and the plugin (`crates/sunbird`).

## License

**GPL-3.0-or-later**. The finished plugin file has parts of Sunbird's SDK (EUPL 1.2) in it and is passed on under GPL version 3;
[details](crates/sunbird/README.md#licenses). Made by [Adamko-10](https://github.com/Adamko-10), written together with Claude (Anthropic's AI).
Not made or checked by Discord or by Sunbird's authors.
