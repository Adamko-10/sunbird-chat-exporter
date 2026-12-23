# Port map: ChatExporter TypeScript -> Rust

Source: `vencord-chat-exporter` at commit 71f5db3 (read only, never changed), plus the `since_last` fix made after it:
commit a07ca45 on the plugin's branch `fable/no-skipped-messages`. Line numbers are for 71f5db3; what the fix added is
listed under "The since_last fix".

Kinds: **pure** = plain logic; **data** = needs messages, names or channels from Discord; **UI** = needs Vencord or
Discord's window; **desktop** = needs files, a clock or the network of a computer.

"The client's" parts are in `crates/sunbird` now, for Sunbird: menus and command in `rows.rs`, `command.rs` and `plugin.rs`, the
progress bar in `progress.rs`, requests to Discord in `discord.rs` and `answers.rs`, saving in `saving.rs`, the marks in
`remembered.rs`, one export from the press to "Saved" in `run.rs`.

## Small files

| TypeScript | kind | Rust |
|---|---|---|
| `dateRange.ts`: `parseWhen`, `buildRange`, `describeRange`, `endOf` | pure | `date_range.rs` |
| `dateRange.ts`: `niceDate`, `snowflakeToDate`, `dateToSnowflake` | pure | `time.rs` |
| `fileTypes.ts`: `parseFileTypes`, `fileMatches` | pure | `file_types.rs` |
| `links.ts`: `linksInText`, `tidy`, `embedLinks`, `buttonLinks`, `linksIn` | pure | `links.rs` |
| `zipNames.ts`: `safeZipName`, `stampForName`, `zipNameFor`, `uniqueZipName` | pure | `names.rs` |
| `zipWriter.ts`: `crc32`, `ZipWriter`, 2 GB parts | pure, writes through a file | `zip_writer.rs`, over the `OutFile` trait in `storage.rs` |
| `progressBar.ts` | UI | not ported: the client draws it, from `Progress::update` |
| `native.ts`: `cleanFileName`, `firstFreePath` | pure / desktop | `names.rs` / desktop crate `Folder` |
| `native.ts`: `allowedUrl`, `zipAddUrl` (retries), `describe`, `zipAddText`, `zipFinish` | data | `download.rs` |
| `native.ts`: `doFetch`, stall timer, content-length check | desktop | the client's `Source::open_file` |
| `native.ts`: `saveExport` | desktop | `Folder` (Downloads); the "Save as" window is the client's |
| `native.ts`: `freeSpace`, `showInFolder`, abandoned-zip cleanup | desktop | `Storage::free_space` exists, the desktop crate doesn't fill it in yet; the other two are the client's |
| `compat.ts`: names, channels, permission check, API | data | traits `Names` and `Source` in `source.rs` |
| `compat.ts`: pop-ups, bot messages, menus, self-check | UI | the client's |
| `compat.ts`: `storeGet`, `storeSet` | desktop | the client saves `Marks` (same JSON as the plugin's) |

## index.tsx

| lines | what | kind | Rust |
|---|---|---|---|
| 20-83 | settings | UI + pure | values: `export::Settings`; the page is the client's |
| 86-110 | `ExportState` | pure | `fetch::Reading`, `Progress` |
| 113-117 | `Who` (several people) | pure | `context::Who` |
| 126-240 | marks, `rememberExport`, `findMark`, `noMarkMessage` | pure | `marks.rs`, `request.rs` (what a whole server remembers: `server_mark.rs`) |
| 253-276 | pop-ups | UI | the client's |
| 279-324 | `apiGet` (rate limits, retries), `fetchPage` | data | `fetch.rs`; waiting goes through `Source::wait` |
| 327-366 | limits, `keeper`, `timeFraction`, texts | pure | `select.rs`, `fetch.rs` |
| 368-426 | `fetchAll` | data | `Fetcher::chat` |
| 429-607 | `findServerTargets` | data | `Fetcher::server_targets` |
| 609-771 | `fetchMany` | data | `Fetcher::server` |
| 774-819, 1138-1167 | titles, avatars, sizes, names | pure (names: data) | `context.rs`, `text.rs`, `model.rs`, `html.rs` |
| 847-906 | `renderMarkdown` | pure (names: data) | `markdown.rs` (links differ on purpose, see 3 and 4 below) |
| 922-1124 | HTML | pure | `html.rs`, `html_message.rs`, `assets/page.css`, `assets/page.js` |
| 1127-1307 | TXT | pure | `txt.rs` |
| 1310-1431 | links only | pure | `txt.rs`, `html.rs`, `select.rs` |
| 1434-1531 | files only | pure | `txt.rs`, `html.rs`, `select.rs` |
| 1534-1559, 1814-1871, 2020-2063, 2149-2208 | JSON | pure | `json.rs` (written message by message, so no 512 MB limit) |
| 1562-1579 | file names | pure | `export.rs`, `names.rs` |
| 1597-1621 | `planFiles` (duplicates) | pure | `select.rs` |
| 1628-1727 | `downloadFiles` | data | `download.rs` |
| 1745-1767 | `save` | desktop | `Storage` |
| 1880-1951 | `saveEverything`, `learnNames` | mixed | `export.rs`, `context.rs` |
| 1966-2228 | `exportChannel`, `exportServer` | mixed | `Exporter::chat`, `Exporter::server` |
| 2230-2312 | right-click menus | UI | the client's |
| 2410-2537 | `/exportchat`: how the options go together | pure | `request.rs` |
| 2322-2409, 2541-2556 | registering the command and menus | UI | the client's |

## The since_last fix (plugin commit a07ca45)

| in the plugin | what it does | Rust |
|---|---|---|
| `ExportMark.behind`, `threadsBehind`, `privateThreads` | saved with a whole-server export: places that couldn't be opened, read or listed, and where they were covered before; active private threads | `ExportMark` in `marks.rs`, the same names in the JSON |
| `coveredTo`, `threadsCoveredTo` | how far an earlier export covered one place | `ExportMark::covered_to`, `threads_covered_to` |
| `serverMark` | what a whole-server export remembers | `server_mark.rs` |
| `isComplete`, `incompleteNote` | which exports count as the last one, and what the note says | `Exporter::remember`, `incomplete_note` |
| `rememberExport` (true or false), `findMark` with file types, keys like `...\|files\|<who>\|<types>` | | `Marks::remember`, `find`, `mark_key` |
| `findServerTargets`: threads back to the missed point, the active list read twice, missed threads by id | | `Fetcher::server_targets`, `find_threads`; `Source::thread` is new |
| `filesMissing`, `gone` | files that could come another time, and ones that can't | `Downloaded::missing`, `Failure::Gone` |

Small differences:

- Fields in a saved mark that the port doesn't know stay in it, also when the next export replaces the mark. The plugin
  drops them then.
- A client that can't list threads has to say so. Without an answer they count as "couldn't be listed", quietly, like
  places without permission.

## Bugs found in the original

"Run" = seen by running the original (71f5db3) on made-up data. 1 and 2 are fixed in the plugin since a07ca45, the others
are still in it.

| # | where | what happens | in Rust |
|---|---|---|---|
| 1 | index.tsx:2068, 2212 | **Messages get skipped for good.** Cancel a `since_last` export half-way: what was read is saved, but the export is remembered as complete. The next `since_last` says "Nothing new" (run: 90 messages lost). | **fixed**, in the plugin too: an export cancelled while reading isn't remembered |
| 2 | index.tsx:2217 | The same for a channel that fails during a whole-server export (no permission, network): the next `since_last` never goes back for it (run: 230 messages). The note does name the failed channel. | **fixed**, in the plugin too: the next one goes back there. That includes channels that can't be opened, and threads that couldn't be listed |
| 3 | index.tsx:893 | `<https://example.com>` (Discord's way to hide a preview) gives a broken link in HTML: the `>` ends up in the address (run). The same happens with quotes, with the full stop or bracket after a link, and with code right behind it. | **fixed** here only: these stay outside the link |
| 4 | index.tsx:884-893 | Formatting runs before links, so `https://x.com/__init__/a` is cut in two, and a link inside `**bold**` isn't clickable (run). Neither is one right after `=` or `'`. | **fixed** here only: links are taken out before the formatting |
| 5 | native.ts:340 with zipNames.ts:67 | Two files of the same long name (147 or 148 characters with date and sender): the export says `... (2).txt`, the zip has `... (2.txt` or `... (.txt` (run). | **fixed**: the zip uses the name the export says |
| 6 | fileTypes.ts:42 | `file_types: constructor` crashes the command, JavaScript finds a built-in of that name (run). | explained like any unknown type |
| 7 | dateRange.ts:97-106 | `from: 9999999999999d` is accepted and then fails with "NaN cannot be converted to a BigInt" (run). | "couldn't read the date" |
| 8 | index.tsx:1303 | A reaction with a deleted server emoji is written as the word `null` in TXT (run). | same |
| 9 | index.tsx:868 with 795 | People mentioned who aren't in Discord's own list for the message are shown by username instead of display name (run). | same |
| 10 | index.tsx:788, 1565 | The file name is cut at 120 characters *after* the date is added, so long names (several people) lose their date and time (run). | same |
| 11 | index.tsx:926, 936 | "1 messages" in the HTML header (run). | same |
| 12 | index.tsx:864 with 886 | `__` in a server emoji's name puts `<u>` into its hover text (run). | same |
| 13 | index.tsx:762 | "Stopped at N" can be shown although nothing was cut off, when the limit is reached exactly and the other channels only have too-old messages (read, not run). | same |
| 14 | index.tsx:1907, 1921 | The export is written before the downloads, so files that then fail still say "saved as" (run). The list in the zip names them. | same |
| 15 | index.tsx:388, 2070 | If the connection stays away for 20 tries while one chat is read, everything read so far is thrown away (read, not run). | same, unless the client sets `keep_partial`: then it's saved, but not remembered as finished, also after errors or a lost permission. The Sunbird plugin does |

| 16 | index.tsx:1081, 1085, 1095 | HTML loads embedded pictures and GIFs from the server they came from when Discord sent no copy of its own, which then learns who opens the page and when; and it does so with "Embed images" off too (run). | **fixed** here only: only Discord's copy is loaded, else there is a link |
| 17 | native.ts: `zipAddUrl` | Links to files run out after about a day and then answer like deleted files. An `only_files` export that takes longer is remembered as complete, and the files never come again (read, not run). | **fixed** here only: the message is asked for a new link |

Not a bug: when a quiet thread is caught up on, "Searched 2 channels" doesn't count it if it turns out to have nothing new.
Other quiet threads aren't counted either. The port does the same.

Known limits of `since_last`, the same in both:

- If Discord never gives the list of active threads, an active thread the client hasn't loaded only comes once it is archived
  or loaded.
- (Only in the plugin.) If the computer's clock runs ahead, a message posted during a long export can still be missed. Here
  the mark never goes past what was there when the channels were listed (`Summary::there_at_start`).
- A private thread that was archived before any export saw it stays left out.
- Exports with dates, or cut short by "Max messages", count as the last export; what they left out doesn't come later.
- If a file keeps failing with a server error, a files-only export never counts, and `since_last` repeats from the same point.

Not a bug, but a gap: messages built from Discord's newer "components" (some bots) have no text field, so only their
link buttons are exported.
