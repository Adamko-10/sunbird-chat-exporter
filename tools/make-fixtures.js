// Writes ../fixtures: what the ORIGINAL plugin answers for made-up input. Run: node tools/make-fixtures.js
// The Rust tests then have to give exactly the same answers. See README.md, "Fixtures".
"use strict";
process.env.TZ = "Europe/Berlin"; // the Rust test clock follows the same rules (tests/common)
const fs = require("fs");
const os = require("os");
const path = require("path");
const { loadPlugin } = require("./load-plugin");
const { data, makeWorld, C, U, DM, GROUP, GUILD } = require("./world");
const scenarios = require("./scenarios");

const OUT = path.join(__dirname, "../fixtures");
const NOW = Date.parse("2026-12-01T12:34:56.789Z");
const write = (name, v) => fs.writeFileSync(path.join(OUT, name), JSON.stringify(v, null, 1) + "\n");

let seed = 42;
const rnd = n => (seed = (seed * 48271) % 2147483647) % n;
const pick = list => list[rnd(list.length)];
const mix = (tokens, max) => Array.from({ length: 1 + rnd(max) }, () => pick(tokens)).join("");

const env = { now: NOW, sysLocale: "en-US", discordLocale: "en-GB", settings: {}, world: makeWorld(), downloads: os.tmpdir() };
const p = loadPlugin(env);
const t = p.index.__t;

function dates() {
    const { parseWhen, buildRange, describeRange, niceDate, snowflakeToDate, dateToSnowflake } = p.req("./dateRange");
    const typed = ["2026-09-15", "2026-9-5", "2026-02-30", "2026-09-15 14:30", "2026-09-15T14:30:59", "2026-09-15, 2:30 pm", "2026-09-15 12:00 am", "2026-09-15 13:00 pm", "2026-09-15 24:00",
        "15.09.2026", "15.9.26", "15.09.", "15.09", "15.09. 14:30", "31.12", "02.12", "03.12.", "31.02.2026", "15.09.202", "15.09.20261", "3/9", "9/3", "15/09", "9/15", "9/15/26", "3/9/2026 08:05", "13/13",
        "15 sep", "15sep", "15 sept.", "1st sep", "2nd march 2025", "3rd of may", "15th. december", "sep 15", "september 15th, 2025", "sep. 3 2024 9:05 a.m.", "15 sept14:30", "15 sep,14:30", "15 sep, 2024", "15 sep ,2024", "15 augustt14:30", "sep 15t14:30", "1stsep",
        "15 foo", "foo 15", "may 2025", "sept. 2024", "xyz 2024", "2025", "0050", "50", "now", "NOW ", "today", "Yesterday", "tomorrow", "7d", "7 days ago", "12h", "3 hrs", "2 weeks", "1w", "1mo", "9m", "10 months ago", "1y", "2 years", "0d", "d", "7dd", "7 days  ago", "7 daysago",
        "https://discord.com/channels/1/2/" + data.messages[C.general.id][3].id, "https://discordapp.com/channels/@me/2/12345678901234567 thanks", "123456789012345678", "99999999999999999999", "1234567890123456", "", "   ", "29 feb", "29.02.2024", "31 mar 2026", "25.10.2026 02:30", "29.03.2026 02:30", "2026-03-29 03:00", "15 sep 2026 1:2", "15  sep\t2026", "5/", "/5", "15.09.2026 at 14:30", "2026-09-15z", "september", "15 septemberr"];
    const bits = ["15", "3", "09", "2026", "26", ".", "/", "-", " ", ", ", "sep", "may", "st", "th", "t", "14:30", "2:05", " pm", "am", "d", " ago", "7", "h"];
    for (let i = 0; i < 1500; i++) typed.push(mix(bits, 6));
    const nows = [NOW, Date.parse("2026-03-31T10:00:00Z"), Date.parse("2028-02-29T23:30:00Z"), Date.parse("2026-10-25T00:30:00Z")];
    const parse = [];
    for (const input of new Set(typed)) for (const now of parse.length < 480 ? nows : [NOW]) for (const dayFirst of [true, false]) {
        const w = parseWhen(input, new Date(now), dayFirst);
        // without a result only one line per input, to keep the file small
        if (w || (dayFirst && now === NOW)) parse.push({ input, now, dayFirst, at: w ? w.at.getTime() : null, unit: w?.unit ?? null });
    }
    const pairs = [["", ""], ["15.09.2026", "22.09.2026"], ["2026-09-15 14:30", "2026-09-15 14:30"], ["may 2025", "may 2025"], ["2025", "2025"], ["7d", "today"], ["7d", "yesterday"], ["yesterday", "7d"], ["tomorrow", ""], ["", "soon"], ["31.12.2026", ""], ["3/9", "9/3"],
        ["", "123456789012345678"], ["24.10.2026", "25.10.2026"], [" 1h ", "now"], ["15.09.2026", "15.09.2026"], ["", "31.12.2027"]];
    const ranges = [];
    for (const [from, to] of pairs) for (const locale of ["en-US", "en-GB"]) {
        const r = buildRange(from, to, new Date(NOW), locale);
        ranges.push({ from, to, now: NOW, locale, error: r.error ?? null, after: r.range?.after?.getTime() ?? null, before: r.range?.before?.getTime() ?? null, text: r.range ? describeRange(r.range, locale) : null });
    }
    const looks = [];
    for (const iso of ["2026-01-05T23:05:09Z", "2026-02-01T00:00:00Z", "2026-03-29T01:00:00Z", "2026-04-30T11:00:01Z", "2026-05-05T10:59:59Z", "2026-06-15T12:00:00Z", "2026-07-04T22:00:00Z", "2026-08-31T21:59:59Z", "2026-09-09T09:09:09Z", "2026-10-25T00:59:59Z", "2026-11-11T11:11:11Z", "2026-12-31T23:00:00Z", "2015-01-01T00:00:00Z"]) {
        const ms = Date.parse(iso);
        for (const locale of ["en-US", "en-GB"]) {
            const q = loadPlugin({ ...env, sysLocale: locale, discordLocale: locale });
            const D = new Date(ms);
            looks.push({ ms, locale, full: q.index.__t.fmtDate(iso), dk: q.index.__t.dkDate(iso), nice: niceDate(D, locale), short: q.index.__t.shortWhen(ms), hm: D.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" }), iso: D.toISOString(), snowflake: dateToSnowflake(D) });
        }
    }
    const ids = [data.guild.id, "1", "0", "4194304", "123456789012345678", U.kettle.id].map(id => ({ id, ms: snowflakeToDate(id).getTime() }));
    write("dates.json", { parse, ranges, looks, ids });
}

function words() {
    const { parseFileTypes, fileMatches } = p.req("./fileTypes");
    const attachments = [{ filename: "a.PNG" }, { filename: "b.jpeg", content_type: "image/jpeg" }, { filename: "noext", content_type: "image/x-odd" }, { filename: "x.tar.gz" }, { filename: "voice", content_type: "Audio/ogg; codecs=opus" }, { filename: "dot." }, {}, { filename: "clip.mp4", content_type: "video/mp4" }, { filename: "doc.pdf", content_type: "application/pdf" }];
    const types = ["", "  ", "png, mp4", "PNG .MP4;*.pdf", "images", "pics, videos", "music|zips", "docs", "voice", "png, p!g, ../x", "p!g", "verylongextension", "images images", "7z/rar", ",,", ".", "*.", "tostring"].map(input => {
        const r = parseFileTypes(input);
        return { input, error: r?.error ?? null, label: r?.label ?? null, matches: r?.label ? attachments.map(a => fileMatches(a, r)) : null };
    });
    write("file_types.json", { attachments, types });

    const { linksInText } = p.req("./links");
    const linkBits = ["https://", "http://", "HTTPS://", "example.com", "/a_b", "(", ")", "[", "]", ".", ",", "!", "*", "~", " ", "\n", "<", ">", "|", "`", "?q=1&r=2", "#x", "ż", "🏮", "'", "\\", "http", ":", "//"];
    const linkTexts = ["", "see https://x.example.com/a.", "https://", "https:///x", "(https://en.example.org/wiki/Foo_(bar))", "[t](https://a.example.com/b)", "||https://a.example.com||"];
    for (let i = 0; i < 700; i++) linkTexts.push(mix(linkBits, 10));
    write("links.json", linkTexts.map(text => ({ text, links: linksInText(text) })));

    const { safeZipName, uniqueZipName, zipNameFor } = p.req("./zipNames");
    const nameBits = ["a", "Łódź", "ß", "ﬁ", "①", "Ⅷ", "ｆｕｌｌ", "é", "e\u0301", "𝒳", "🏮", "漢字", " ", "  ", ".", "..", "_", "/", "\\", ":", "?", "con", "NUL", ".txt", ".jpeg", "\t", "\n", "½", "™", "Ǆ", "ấ", "한", "x".repeat(60), "-", "ı", "ﷺ"];
    const raws = ["", ".", "..", "CON", "con.txt", "com1.zip", "lpt9", "_", "- .", "🏮.png", "../../etc/passwd", "a".repeat(200), "a".repeat(200) + ".jpeg", "a".repeat(146) + " .jpeg", "x." + "y".repeat(200), "Zażółć gęślą jaźń.pdf"];
    for (let i = 0; i < 700; i++) raws.push(mix(nameBits, 7));
    const taken = new Set();
    const unique = ["a.jpg", "A.JPG", "a.jpg", "a (2).jpg", "noext", "noext", ".hidden", ".hidden", "x.averylongextension", "x.averylongextension", "b".repeat(146) + ".jpg", "b".repeat(146) + ".jpg"].map(name => ({ name, got: uniqueZipName(name, taken) }));
    const { cleanFileName, allowedUrl } = p.native.__t;
    const exportNames = ["[ChatExporter] a_b_1.txt", "a/b\\c:d.html", "x", "con.json", "...", "", "a".repeat(200) + ".html", "name. ", "tab\tname.txt", " lead.txt", "x.exe", "a.TXT", "🏮.json", "nul"].map(raw => ({ raw, got: cleanFileName(raw) }));
    const urls = ["https://cdn.discordapp.com/a/b.png?x=1", "http://cdn.discordapp.com/a", "https://media.discordapp.net/x", "https://discordapp.net/x", "https://evil.example.com/cdn.discordapp.com", "https://cdn.discordapp.com.evil.example.com/", "https://cdn.discordapp.com@evil.example.com/", "https://CDN.discord.com/x", "nonsense", "https://x.discordapp.net:443/y", "file:///c:/x", ""].map(url => ({ url, ok: allowedUrl(url) !== null }));
    write("names.json", { safe: raws.map(raw => ({ raw, got: safeZipName(raw) })), unique, stamp: { ms: NOW, got: zipNameFor(new Date(NOW), "marigold_fox", "image0.jpg"), empty: zipNameFor(new Date(NOW), "", "") }, exportNames, urls,
        fileNames: ["a/b:c*d", "x".repeat(130), "x".repeat(119) + "🏮", "line\nbreak\r\n?", ""].map(raw => ({ raw, got: t.safeFileName(raw).toWellFormed() })) });
}

function text() {
    const msg = { mentions: [{ id: U.tin.id, username: "tin_whistle", global_name: "Tin & co" }] };
    const bits = ["*", "**", "***", "_", "__", "~~", "||", "`", "```", "\n", " ", "a", "word", "ż", "🏮", "<", ">", "&", "\"", "# ", "## ", "> ", "-# ", "[", "](", ")", "https://x.example.com/a_b_c", "http://y.example.com/_z_", "<@" + U.tin.id + ">", "<@!" + U.fox.id + ">", "<@&" + data.roles[0].id + ">", "<#" + C.news.id + ">", "<:e_e:123>", "<a:b:456>", "<t:1789372800>", "<t:1789372800:F>", "js\n", ".", "\r", "\u2028", "="];
    const texts = ["", "```js\ncode\n```", "```code```", "```\n\nx```", "``````", "````x````", "`a``b`", "*a*b* c*", "**a*", "***x***", "_a_b_ c_", "[a](https://x.example.com/(b))", "<https://x.example.com>", "https://a.example.com/__x__/y", "#### no", "#  two", ">>> no", "> # both", "-# x\n-# y", "<@999>", "<@&999>", "<#999>", "<t:99999999999999999>", "**https://b.example.com**"];
    for (let i = 0; i < 2500; i++) texts.push(mix(bits, 12));
    write("markdown.json", { mentions: msg.mentions, guildId: GUILD.id, cases: texts.map(x => ({ text: x, html: t.renderMarkdown(x, msg, GUILD.id) })) });

    const sizes = [0, 1, 1023, 1024, 1075, 1126, 1280, 1536, 1048575, 1048576, 1310720, 5767168, 1073741823, 1073741824, 1079110533, 2684354560, 1099511627776];
    for (let i = 0; i < 200; i++) sizes.push(rnd(2147483647) >> rnd(24));
    const nums = ["0", "-0", "1.0", "1.50", "1e3", "1e21", "1.5e300", "1e-6", "1e-7", "0.1", "123456789012", "9007199254740993", "-2.5", "3.0000000000000004", "100000000000000000000", "12345678901234567890"];
    write("numbers.json", {
        sizes: sizes.map(n => ({ n, got: t.fmtSize(n), grouped: n.toLocaleString("en-US") })),
        json: nums.map(raw => ({ raw, got: JSON.stringify(JSON.parse(raw)) })),
        strings: ["\u0000\u0001\u001f\u007f\b\f\n\r\t\"\\/", "ż🏮\u2028", "<>&'"].map(s => ({ s, got: JSON.stringify(s) }))
    });
}

/** zips from the original writer with small limits, so the split into parts can be compared byte for byte */
async function zips() {
    const { ZipWriter, crc32 } = p.req("./zipWriter");
    const cases = [
        { name: "one", partBytes: 2_000_000_000, partEntries: 65_000, entries: [["a.txt", "hello"], ["empty.bin", ""], ["b/ż.txt", "zażółć"]] },
        { name: "by-bytes", partBytes: 700, partEntries: 65_000, entries: Array.from({ length: 9 }, (_, i) => [`file ${i}.txt`, "z".repeat(40 * i)]) },
        { name: "by-count", partBytes: 2_000_000_000, partEntries: 2, entries: Array.from({ length: 5 }, (_, i) => [`n${i}`, String(i)]) },
        { name: "discarded", partBytes: 2_000_000_000, partEntries: 65_000, discard: [1], entries: [["keep", "1"], ["drop", "22222"], ["keep2", "3"]] },
        { name: "nothing", partBytes: 100, partEntries: 10, entries: [] },
        { name: "only-discarded", partBytes: 100, partEntries: 10, discard: [0], entries: [["drop", "x"]] },
        { name: "too-big-first", partBytes: 50, partEntries: 10, entries: [["big", "b".repeat(200)], ["small", "s"]] }
    ];
    const when = [Date.parse("2026-09-15T14:11:23Z"), Date.parse("1975-01-01T00:00:00Z"), Date.parse("2200-01-01T00:00:00Z")];
    for (const c of cases) {
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), "chat-exporter-zip-"));
        const w = new ZipWriter(async n => path.join(dir, `part${n}.zip`), { partBytes: c.partBytes, partEntries: c.partEntries });
        c.when = [];
        for (const [i, [name, body]] of c.entries.entries()) {
            const ms = when[i % 3];
            c.when.push(ms);
            const e = await w.beginEntry(name, ms, Buffer.byteLength(body));
            // two writes, so the running checksum is tested too
            const b = Buffer.from(body);
            await e.write(b.subarray(0, b.length >> 1));
            await e.write(b.subarray(b.length >> 1));
            if (c.discard?.includes(i)) await e.discard(); else await e.commit();
        }
        c.parts = (await w.finish()).map(f => fs.readFileSync(f).toString("hex"));
        fs.rmSync(dir, { recursive: true });
    }
    write("zips.json", { crc: crc32(0, Buffer.from("123456789")), cases });
}

/** whole exports: /exportchat itself, from the typed options to the finished files */
async function exportsEndToEnd() {
    const root = path.join(OUT, "exports");
    fs.rmSync(root, { recursive: true, force: true });
    const channels = { ...C, dm: DM, group: GROUP };
    const result = [];
    for (const s of scenarios) {
        const downloads = fs.mkdtempSync(path.join(os.tmpdir(), "chat-exporter-e2e-"));
        const stored = {};
        const steps = [];
        for (const [i, step] of s.steps.entries()) {
            const now = NOW + i * 86_400_000;
            const world = makeWorld(i ? data.later : []);
            const e = { now, sysLocale: s.sysLocale ?? "en-US", discordLocale: s.discordLocale ?? "en-GB", settings: s.settings ?? {}, world, downloads, stored };
            const q = loadPlugin(e);
            const channel = world.channel(channels[step.channel].id);
            const args = Object.entries(step.args ?? {}).map(([name, value]) => ({ name, value: /^user/.test(name) ? U[value].id : value }));
            const before = new Set(fs.readdirSync(downloads));
            await q.plugin.commands[0].execute(args, { channel });
            while (q.index.__t.running.size) await new Promise(r => setImmediate(r));
            const made = fs.readdirSync(downloads).filter(f => !before.has(f)).sort();
            const dir = path.join(root, s.name);
            const saved = made.map((name, n) => {
                fs.mkdirSync(dir, { recursive: true });
                const as = `${i + 1}-${n + 1}${path.extname(name)}`;
                fs.copyFileSync(path.join(downloads, name), path.join(dir, as));
                return { name, as: `exports/${s.name}/${as}` };
            });
            steps.push({ channel: channel.id, now, args: Object.fromEntries(args.map(a => [a.name, a.value])), notes: q.notes, files: saved });
        }
        fs.rmSync(downloads, { recursive: true });
        result.push({ name: s.name, sysLocale: s.sysLocale ?? "en-US", discordLocale: s.discordLocale ?? "en-GB", settings: s.settings ?? {}, steps, marks: stored.ChatExporter_lastExports ?? {} });
    }
    write("exports.json", result);
}

(async () => {
    fs.mkdirSync(OUT, { recursive: true });
    write("world.json", data);
    dates();
    words();
    text();
    await zips();
    await exportsEndToEnd();
    console.log("fixtures written to", OUT);
})();
