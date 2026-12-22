// Does "since last export" ever skip a message? Runs the plugin's own code on a made-up server that breaks at random:
// exports get cancelled, channels fail or can't be opened, thread lists don't load, threads get archived or deleted, people
// keep posting (also while an export runs), the PC's clock is wrong.
// Whatever happens, after one more undisturbed export every message has to be in at least one of the saved files.
//   CHAT_EXPORTER_TS=<plugin folder> node tools/skip-tests.js [how many random runs]
"use strict";
const fs = require("fs"), os = require("os"), path = require("path");
const { loadPlugin } = require("./load-plugin");

const EPOCH = 1420070400000;
const DAY = 86_400_000;
const idAt = (ms, n) => ((BigInt(ms - EPOCH) << 22n) + BigInt(n % 4_000_000)).toString();
const cmp = (a, b) => a.length - b.length || (a < b ? -1 : a > b ? 1 : 0);
const U = { id: idAt(EPOCH + 1000, 1), username: "fox", global_name: null, discriminator: "0", avatar: null };
const V = { id: idAt(EPOCH + 2000, 2), username: "tin", global_name: null, discriminator: "0", avatar: null };

class Server {
    constructor() {
        this.now = Date.parse("2026-03-01T00:00:00Z");
        this.n = 10;
        this.id = this.newId();
        this.channels = [];
        this.threads = [];
        this.gone = new Set();
        /** channels you can't open right now */
        this.locked = new Set();
        /** how far the PC's clock is ahead (ms) */
        this.skew = 0;
        this.calls = 0;
        this.calm();
    }
    /** nothing goes wrong from here on */
    calm() { this.fail = () => 0; this.onCall = () => { }; this.calls = 0; }
    newId() { this.now += 1000; return idAt(this.now, ++this.n); }
    channel(name, type = 0) {
        const c = { id: this.newId(), type, name, position: this.channels.length, guild_id: this.id, parent_id: null, messages: [] };
        this.channels.push(c);
        return c;
    }
    /** type 12 = a private one you're in: only listed while it's active */
    thread(parent, name, type = 11) {
        const t = { id: this.newId(), type, name, guild_id: this.id, parent_id: parent.id, messages: [], archived: null };
        this.threads.push(t);
        return t;
    }
    say(c, author = U, extra = {}) {
        const id = this.newId();
        c.messages.push({ type: 0, id, channel_id: c.id, content: `m${id}`, author, timestamp: new Date(this.now).toISOString(), edited_timestamp: null, mentions: [], mention_roles: [], attachments: [], embeds: [], ...extra });
        c.archived = null;
        return id;
    }
    all() { return [...this.channels, ...this.threads].filter(c => !this.gone.has(c.id)); }
    raw(c) { return { id: c.id, type: c.type, name: c.name, position: c.position, guild_id: c.guild_id, parent_id: c.parent_id, last_message_id: c.messages.at(-1)?.id ?? null, ...(c.type > 10 ? { thread_metadata: { archived: !!c.archived, archive_timestamp: new Date(c.archived ?? this.now).toISOString() } } : {}) }; }
    store(c) { const { last_message_id, ...x } = this.raw(c); return { ...x, lastMessageId: last_message_id }; }
    async get({ url, query = {} }) {
        this.onCall(++this.calls);
        const status = this.fail(url);
        if (status) throw { status, body: { message: "broken" } };
        let m;
        const byId = id => this.all().find(c => c.id === id);
        if ((m = /^\/channels\/(\d+)\/messages$/.exec(url))) {
            const c = byId(m[1]);
            if (!c) throw { status: 404, body: { message: "Unknown Channel" } };
            return { body: structuredClone(c.messages.filter(x => !query.before || cmp(x.id, query.before) < 0).reverse().slice(0, query.limit)) };
        }
        if (/\/threads\/active$/.test(url)) return { body: { threads: this.all().filter(t => t.type === 11 && !t.archived).map(t => this.raw(t)), members: [] } };
        if ((m = /^\/channels\/(\d+)\/threads\/archived\/public$/.exec(url))) {
            const size = 3; // small pages, so going back through them is tested
            const list = this.all().filter(t => t.type === 11 && t.parent_id === m[1] && t.archived && (!query.before || t.archived < Date.parse(query.before))).sort((a, b) => b.archived - a.archived);
            return { body: { threads: list.slice(0, size).map(t => this.raw(t)), has_more: list.length > size } };
        }
        if ((m = /^\/channels\/(\d+)$/.exec(url)) && byId(m[1])) return { body: this.raw(byId(m[1])) };
        throw { status: 404, body: { message: "Unknown" } };
    }
    world() {
        return {
            common: (env, toasts) => ({
                RestAPI: { get: q => this.get(q) },
                ChannelStore: {
                    getChannel: id => { const c = this.channels.find(x => x.id === id); return c && this.store(c); },
                    getMutableGuildChannelsForGuild: () => Object.fromEntries(this.channels.filter(c => !this.gone.has(c.id)).map(c => [c.id, this.store(c)])),
                    getAllThreadsForParent: id => this.all().filter(t => t.type === 12 && t.parent_id === id && !t.archived).map(t => this.store(t))
                },
                UserStore: { getUser: id => [U, V].find(u => u.id === id) },
                GuildStore: { getGuild: id => id === this.id ? { id, name: "Test" } : undefined },
                GuildRoleStore: { getRole: () => undefined }, LocaleStore: { locale: "en-GB" }, PermissionStore: { can: (_bit, c) => !this.locked.has(c.id) },
                Menu: { MenuItem: "item", MenuSeparator: "separator" }, showToast: t => toasts.push(t.text)
            }),
            fetchFile: async () => new Response("file", { status: 200 })
        };
    }
}

class Exporter {
    constructor(server, settings = {}) {
        this.s = server; this.settings = settings; this.stored = {};
        this.downloads = fs.mkdtempSync(path.join(os.tmpdir(), "chat-exporter-skip-"));
        this.seen = new Map();
    }
    /** one export; cancelAt = stop it at that request, during = what else happens at each request, file = what a download answers. Returns its notes and message ids. */
    async run(args, { cancelAt, channel, cancelOnFile, during, file } = {}) {
        const s = this.s;
        s.now += 5000;
        s.calls = 0;
        const world = s.world();
        const p = loadPlugin({ now: s.now + s.skew, sysLocale: "en-GB", discordLocale: "en-GB", settings: { saveFiles: false, delayMs: 0, ...this.settings }, world, downloads: this.downloads, stored: this.stored });
        const cancel = () => { for (const st of p.index.__t.running.values()) { st.cancelled = true; if (st.zipId) p.native.zipCancel?.({}, st.zipId); } };
        s.onCall = n => { if (n === cancelAt) cancel(); during?.(n); };
        if (file) world.fetchFile = async () => file();
        if (cancelOnFile) world.fetchFile = async () => { cancel(); return new Response("file", { status: 200 }); };
        const before = new Set(fs.readdirSync(this.downloads));
        const c = channel ?? s.channels[0];
        await p.plugin.commands[0].execute(Object.entries({ format: "json", ...args }).map(([name, value]) => ({ name, value })), { channel: s.store(c) });
        while (p.index.__t.running.size) await new Promise(r => setImmediate(r));
        s.onCall = () => { };
        const ids = [];
        for (const f of fs.readdirSync(this.downloads)) if (!before.has(f) && f.endsWith(".json")) {
            const j = JSON.parse(fs.readFileSync(path.join(this.downloads, f), "utf8"));
            for (const m of j.messages ?? j.channels?.flatMap(x => x.messages) ?? []) ids.push(m.id);
            for (const m of j.files ?? []) ids.push(m.messageId ?? m.message_id ?? m.id);
        }
        for (const f of fs.readdirSync(this.downloads)) fs.rmSync(path.join(this.downloads, f));
        for (const id of ids) this.seen.set(id, (this.seen.get(id) ?? 0) + 1);
        return { ids, notes: p.notes, mark: Object.values(this.stored.ChatExporter_lastExports ?? {}) };
    }
    missing() { return this.s.all().flatMap(c => c.messages.filter(m => !this.seen.has(m.id)).map(m => `${c.name}:${m.id}`)); }
    twice() { return [...this.seen.values()].filter(n => n > 1).length; }
    close() { fs.rmSync(this.downloads, { recursive: true, force: true }); }
}

let bad = 0;
const check = (name, ok, more = "") => { console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : `  ${more}`}`); if (!ok) bad++; };
const ALL = { channels: "all" }, NEW = { channels: "all", since_last: true };
const many = (s, c, n, author) => { for (let i = 0; i < n; i++) s.say(c, author); };
let attId = 100;
const withFile = ext => ({ attachments: [{ id: String(++attId), filename: `f${attId}.${ext}`, size: 4, url: `https://cdn.discordapp.com/attachments/1/${attId}/f${attId}.${ext}`, proxy_url: "" }] });
const failing = (...ids) => url => ids.some(id => url.includes(`/channels/${id}/`)) ? 400 : 0;

async function named() {
    { // one chat, cancelled half-way
        const s = new Server(), c = s.channel("general"), e = new Exporter(s);
        many(s, c, 50); await e.run({}); many(s, c, 330);
        const half = await e.run({ since_last: true }, { cancelAt: 2 });
        check("one chat: cancelling saves what was read", half.ids.length === 200, half.ids.length);
        check("one chat: and says it doesn't count", half.notes.some(n => /doesn't count as your last export/.test(n)), half.notes.join("|"));
        await e.run({ since_last: true });
        check("one chat: the next one has the rest", !e.missing().length, e.missing().length);
        const again = await e.run({ since_last: true });
        check("one chat: then there's nothing new", !again.ids.length, again.ids.length);
        e.close();
    }
    { // the very first export cancelled
        const s = new Server(), c = s.channel("general"), e = new Exporter(s);
        many(s, c, 330);
        const half = await e.run({}, { cancelAt: 1 });
        check("first export cancelled: not remembered", !half.mark.length && half.notes.some(n => /needs a finished one/.test(n)), half.notes.join("|"));
        e.close();
    }
    { // cancelled during the last page: everything was read, so it counts
        const s = new Server(), c = s.channel("general"), e = new Exporter(s);
        many(s, c, 250);
        const r = await e.run({}, { cancelAt: 3 });
        check("cancelled after the last page was read: remembered", r.ids.length === 250 && r.mark.length === 1, `${r.ids.length} ${r.mark.length}`);
        e.close();
    }
    { // a failing channel in a server export
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s);
        many(s, a, 30); many(s, b, 230); await e.run(ALL);
        many(s, a, 20); many(s, b, 150);
        s.fail = failing(b.id);
        const r = await e.run(NEW);
        check("server: a failing channel is remembered as missing", r.mark[0]?.behind?.[b.id] && r.notes.some(n => /goes back for it/.test(n)), JSON.stringify(r.mark[0]));
        s.calm(); many(s, a, 5);
        const next = await e.run(NEW);
        check("server: the next one goes back for it, and only for it", next.ids.length === 155 && !e.missing().length && !e.twice(), `${next.ids.length} missing ${e.missing().length} twice ${e.twice()}`);
        check("server: then it's settled", !next.mark[0].behind);
        e.close();
    }
    { // a channel that failed in the first export of all
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s);
        many(s, a, 30); many(s, b, 230);
        s.fail = failing(b.id); await e.run(ALL); s.calm(); many(s, a, 1);
        const r = await e.run(NEW);
        check("server: a channel that never worked is read from its start", r.ids.length === 231 && !e.missing().length, r.ids.length);
        e.close();
    }
    { // no permission: tried again quietly
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s);
        many(s, a, 3); many(s, b, 3);
        s.fail = url => failing(b.id)(url) ? 403 : 0;
        const r = await e.run(ALL);
        check("server: no permission isn't announced every time", !r.notes.some(n => /goes back for it/.test(n)) && r.mark[0].behind?.[b.id] === "0", r.notes.join("|"));
        e.close();
    }
    { // a thread that failed, then got archived behind several pages of others
        const s = new Server(), a = s.channel("a"), t = s.thread(a, "t"), e = new Exporter(s);
        many(s, a, 3); many(s, t, 40);
        s.fail = failing(t.id); await e.run(ALL); s.calm();
        t.archived = s.now += 1000;
        const others = Array.from({ length: 12 }, (_, i) => s.thread(a, `x${i}`));
        for (const o of others) { s.say(o); }
        await e.run(NEW);
        for (const o of others) { s.say(o); o.archived = s.now += 1000; }
        await e.run(NEW);
        check("server: a failed thread that got archived is found again", !e.missing().length, e.missing().length);
        e.close();
    }
    { // the list of old threads of a channel didn't load
        const s = new Server(), a = s.channel("a"), e = new Exporter(s);
        s.say(a); await e.run(ALL);
        const seen = s.thread(a, "seen"), lost = s.thread(a, "lost");
        many(s, seen, 5); many(s, lost, 5); lost.archived = s.now += 1000;
        s.fail = url => /archived/.test(url) ? 400 : 0;
        const r = await e.run(NEW);
        check("threads: a list that didn't load is remembered", r.mark[0].threadsBehind?.[a.id], JSON.stringify(r.mark[0]));
        s.calm(); s.say(a); await e.run(NEW);
        check("threads: the missed thread comes with the next one, the others don't come twice", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // the list of active threads didn't load, and the thread got archived meanwhile
        const s = new Server(), a = s.channel("a"), e = new Exporter(s);
        s.say(a); await e.run(ALL);
        const t = s.thread(a, "t"); many(s, t, 5); s.say(a);
        s.fail = url => /active/.test(url) ? 400 : 0; await e.run(NEW);
        s.calm(); t.archived = s.now += 1000; s.say(a); await e.run(NEW);
        check("threads: the same for the list of active ones", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // only files: cancelled downloads
        const s = new Server(), c = s.channel("general"), e = new Exporter(s, { saveFiles: true });
        const att = i => ({ attachments: [{ id: String(100 + i), filename: `f${i}.txt`, size: 4, url: `https://cdn.discordapp.com/attachments/1/${100 + i}/f${i}.txt`, proxy_url: "" }] });
        for (let i = 0; i < 4; i++) s.say(c, U, att(i));
        const r = await e.run({ only_files: true }, { cancelOnFile: true });
        check("only files: cancelled downloads don't count as done", !r.mark.length && r.notes.some(n => /doesn't count/.test(n)), r.notes.join("|"));
        const r2 = await e.run({ only_files: true });
        check("only files: finished ones do", r2.mark.length === 1);
        const s2 = await e.run({ files: true }, { cancelOnFile: true });
        check("messages with files: cancelling only the downloads still counts, the messages are all saved", s2.mark.length === 2, s2.mark.length);
        e.close();
    }
    { // no access for a while, to a channel and to the threads in it
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), t = s.thread(b, "t"), e = new Exporter(s);
        many(s, a, 5); many(s, b, 5); many(s, t, 5); await e.run(ALL);
        many(s, a, 3); many(s, b, 7); many(s, t, 7); s.locked.add(b.id);
        const r = await e.run(NEW);
        check("no access: not announced, and not asked for", !r.notes.some(n => /goes back for it/.test(n)) && s.calls <= 5, `${s.calls} ${r.notes.join("|")}`);
        t.archived = s.now += 1000; many(s, a, 1); await e.run(NEW);
        s.locked.clear(); many(s, a, 1); await e.run(NEW);
        check("no access: caught up on once it's open again", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        many(s, a, 1); const last = await e.run(NEW);
        check("no access: then it's settled", last.ids.length === 1 && !last.mark[0].behind && !last.mark[0].threadsBehind, JSON.stringify(last.mark[0]));
        e.close();
    }
    { // what the note after a cancelled export promises
        const s = new Server(), c = s.channel("general"), e = new Exporter(s);
        many(s, c, 50, V); many(s, c, 5); await e.run({ user: U.id }); many(s, c, 250, V);
        const one = await e.run({}, { cancelAt: 1 });
        check("note: says when the export before only had one person", one.notes.some(n => /which only had fox's messages/.test(n)) && !one.notes.some(n => /nothing gets skipped/.test(n)), one.notes.at(-1));
        await e.run({ from: "today" });
        many(s, c, 250); const full = await e.run({}, { cancelAt: 1 });
        check("note: a cancelled full export promises nothing", full.notes.some(n => /run this export again/.test(n)) && !full.notes.some(n => /nothing gets skipped/.test(n)), full.notes.at(-1));
        const since = await e.run({ since_last: true }, { cancelAt: 1 });
        check("note: a cancelled since_last does", since.notes.some(n => /nothing gets skipped/.test(n)), since.notes.at(-1));
        e.close();
    }
    { // user accounts may never get the list of active threads
        const s = new Server(), a = s.channel("a"), e = new Exporter(s), calls = [];
        many(s, a, 2);
        for (let i = 0; i < 60; i++) { const t = s.thread(a, `t${i}`); s.say(t); t.archived = s.now += 1000; }
        const t = s.thread(a, "active"); many(s, t, 3);
        s.fail = url => /active/.test(url) ? 403 : 0;
        await e.run(ALL);
        for (let i = 0; i < 3; i++) { many(s, a, 1); await e.run(NEW); calls.push(s.calls); }
        check("no active list ever: old threads aren't all listed again each time", calls.every(n => n <= 4), calls);
        t.archived = s.now += 1000; many(s, a, 1); await e.run(NEW);
        check("no active list ever: a thread comes once it's archived", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // a channel's old threads didn't load, then the active list doesn't: a thread that is active again must not be forgotten
        const s = new Server(), a = s.channel("a"), e = new Exporter(s);
        many(s, a, 1); await e.run(ALL);
        const t = s.thread(a, "t"); many(s, t, 5); t.archived = s.now += 1000; many(s, a, 1);
        s.fail = url => /archived/.test(url) ? 400 : 0; await e.run(NEW);
        many(s, t, 1); many(s, a, 1);
        s.fail = url => /active/.test(url) ? 400 : 0; await e.run(NEW);
        s.calm(); many(s, a, 1); await e.run(NEW);
        check("threads: first one list is missing, then the other", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // private threads
        const s = new Server(), a = s.channel("a"), t = s.thread(a, "failed", 12), u = s.thread(a, "read", 12), e = new Exporter(s);
        many(s, a, 2); many(s, t, 4); many(s, u, 4);
        s.fail = failing(t.id); await e.run(ALL); s.calm();
        many(s, u, 3); t.archived = u.archived = s.now += 1000;
        many(s, a, 1); await e.run(NEW);
        check("private threads: archived ones are caught up on", !e.missing().length && !e.twice(), `missing ${e.missing()} twice ${e.twice()}`);
        many(s, a, 1); const r = await e.run(NEW), calls = s.calls;
        check("private threads: and then left alone", !r.mark[0].behind && calls <= 4, `${calls} ${JSON.stringify(r.mark[0].behind)}`);
        e.close();
    }
    { // someone posts in an archived thread after the active ones were listed
        const s = new Server(), a = s.channel("a"), t = s.thread(a, "t"), e = new Exporter(s);
        many(s, a, 2); many(s, t, 3); await e.run(ALL);
        many(s, t, 2); t.archived = s.now += 1000; many(s, a, 1);
        await e.run(NEW, { during: n => { if (n === 2) s.say(t); } });
        many(s, a, 1); await e.run(NEW);
        check("threads: one that becomes active while they're listed", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // the PC's clock is 2 minutes fast
        const s = new Server(), a = s.channel("a"), e = new Exporter(s);
        many(s, a, 5); s.skew = 120_000; await e.run(ALL);
        many(s, a, 20); s.now += DAY; many(s, a, 1); await e.run(NEW);
        check("a fast PC clock skips nothing", !e.missing().length && !e.twice(), `missing ${e.missing().length} twice ${e.twice()}`);
        e.close();
    }
    { // only files: failed downloads
        const s = new Server(), c = s.channel("general"), e = new Exporter(s, { saveFiles: true });
        for (let i = 0; i < 4; i++) s.say(c, U, withFile("png"));
        const r = await e.run({ only_files: true }, { file: () => new Response("no", { status: 500 }) });
        check("only files: failed downloads don't count as done", !r.mark.length && r.notes.some(n => /files couldn't be downloaded, so it doesn't count/.test(n)), r.notes.at(-1));
        const gone = await e.run({ only_files: true }, { file: () => new Response("no", { status: 404 }) });
        check("only files: files that are gone from Discord don't hold it up", gone.mark.length === 1, gone.notes.at(-1));
        e.close();
    }
    { // links with files: cancelled downloads
        const s = new Server(), c = s.channel("general"), e = new Exporter(s);
        s.say(c, U, { content: "https://example.com/x" }); for (let i = 0; i < 4; i++) s.say(c, U, withFile("png"));
        const r = await e.run({ links: true, files: true }, { cancelOnFile: true });
        check("links with files: cancelled downloads don't count as done", !r.mark.length, r.notes.at(-1));
        const plain = await e.run({ links: true });
        check("links without files: count", plain.mark.length === 1, plain.notes.at(-1));
        e.close();
    }
    { // file types
        const s = new Server(), c = s.channel("general"), e = new Exporter(s, { saveFiles: true });
        const files = r => Number(/the list of (\d+) file/.exec(r.notes.join(" "))?.[1] ?? 0);
        s.say(c, U, withFile("pdf")); s.say(c, U, withFile("png"));
        await e.run({ only_files: true, file_types: "images" });
        const warned = await e.run({ only_files: true, since_last: true });
        check("file types: says when the last export only had some", warned.notes.some(n => /which only had images files/.test(n)), warned.notes[0]);
        await e.run({ only_files: true });
        s.say(c, U, withFile("pdf")); s.say(c, U, withFile("png"));
        await e.run({ only_files: true, file_types: "images" });
        const all = await e.run({ only_files: true, since_last: true });
        check("file types: an export of some doesn't move the one of all", files(all) === 2, files(all));
        s.say(c, U, withFile("png"));
        const some = await e.run({ only_files: true, file_types: "images", since_last: true });
        check("file types: one of all counts for some", files(some) === 1, files(some));
        e.close();
    }
    { // Max messages with a channel that fails: go back as far as that export went, not to the very beginning
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s, { maxMessages: 10 });
        many(s, b, 500); for (let i = 0; i < 30; i++) { s.say(a); s.say(b); }
        s.fail = failing(b.id); await e.run(ALL); s.calm(); many(s, a, 1);
        const r = await e.run(NEW);
        check("max messages: a failed channel isn't read from its start", r.ids.length === 11, r.ids.length);
        e.close();
    }
    { // an older date range that isn't remembered promises nothing
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s);
        many(s, a, 5); many(s, b, 5); s.now += 5 * DAY; many(s, a, 5); await e.run({ ...ALL, from: "yesterday" });
        s.fail = failing(b.id);
        const r = await e.run({ ...ALL, to: "3d" });
        check("a range that isn't remembered doesn't say it goes back", !r.notes.some(n => /goes back for it/.test(n)), r.notes.at(-1));
        e.close();
    }
    { // Max messages and dates stay as they were
        const s = new Server(), a = s.channel("a"), b = s.channel("b"), e = new Exporter(s, { maxMessages: 10 });
        many(s, a, 30); many(s, b, 30);
        const r = await e.run(ALL);
        check("max messages: still remembered", r.ids.length === 10 && r.mark.length === 1);
        e.close();
    }
}

function random(seed) { let x = seed * 7919 + 13; return n => (x = (x * 48271) % 2147483647) % n; }

async function fuzz(seed) {
    const rnd = random(seed), s = new Server(), e = new Exporter(s), log = [];
    // some PCs have a wrong clock, some accounts never get the list of active threads
    const wrongClock = seed % 4 === 1, neverActive = seed % 4 === 2;
    if (wrongClock) s.skew = (rnd(240) - 60) * 60_000;
    for (let i = 0; i < 2 + rnd(3); i++) s.channel(`c${i}`, rnd(4) ? 0 : 5);
    let clean = true, done = false, mark;
    // (a private thread that was archived before any export saw it is left out, that's how it's described)
    const canArchive = c => c.type === 11 || (c.type === 12 && !!(mark?.privateThreads?.includes(c.id) || mark?.behind?.[c.id]));
    const life = () => {
        for (let i = 0; i < 3 + rnd(8); i++) {
            s.now += rnd(DAY);
            const all = s.all(), c = all[rnd(all.length)], what = rnd(10);
            if (what === 0) s.say(s.thread(s.channels[rnd(s.channels.length)], `t${s.threads.length}`, rnd(5) ? 11 : 12));
            else if (what === 1 && canArchive(c)) c.archived = s.now += 1000;
            else if (what === 2 && rnd(3) === 0) s.say(s.channel(`c${s.channels.length}`));
            else if (what === 3 && c.type > 10 && rnd(4) === 0) s.gone.add(c.id);
            else for (let k = 0; k < 1 + rnd(rnd(6) ? 12 : 160); k++) s.say(c, rnd(2) ? U : V);
        }
    };
    life();
    for (let step = 0; step < 4 + rnd(6); step++) {
        const since = done && rnd(6) > 0;
        const broken = new Set(s.all().filter(() => rnd(5) === 0).map(c => c.id));
        const noActive = rnd(6) === 0, noOld = new Set(s.channels.filter(() => rnd(6) === 0).map(c => c.id));
        const calm = rnd(3) === 0;
        s.calm();
        s.locked = new Set(calm ? [] : s.channels.filter(() => rnd(6) === 0).map(c => c.id));
        s.fail = url => {
            if (/active/.test(url) && neverActive) return 403;
            if (calm) return 0;
            const m = /^\/channels\/(\d+)(\/threads)?/.exec(url);
            if (/active/.test(url)) return noActive ? 400 : 0;
            return m && (m[2] ? noOld.has(m[1]) : broken.has(m[1])) ? 400 : 0;
        };
        const cancelAt = !calm && rnd(3) === 0 ? 1 + rnd(14) : undefined;
        // people post while it runs, also in threads that were archived (with a wrong clock that can't be told apart)
        const busyAt = !wrongClock && rnd(3) === 0 ? 1 + rnd(12) : 0;
        const during = n => {
            if (n < busyAt || n > busyAt + 2) return;
            const all = s.all().filter(c => c.type !== 12 || !c.archived), c = all[rnd(all.length)];
            if (canArchive(c) && !c.archived && rnd(3) === 0) c.archived = s.now += 1000;
            else s.say(c);
        };
        const r = await e.run(since ? NEW : ALL, { cancelAt, during: busyAt ? during : undefined });
        log.push(`${since ? "new" : "all"}${calm ? " calm" : ` broken ${broken.size} active ${noActive} old ${noOld.size} locked ${s.locked.size} cancel ${cancelAt}`} busy ${busyAt} -> ${r.ids.length}`);
        if (!calm) clean = false;
        done = r.mark.length > 0;
        mark = r.mark[0];
        life();
    }
    s.calm();
    s.locked.clear();
    s.say(s.channels[0]);
    if (neverActive) { // then a thread only comes once it's archived
        s.fail = url => /active/.test(url) ? 403 : 0;
        for (const t of s.threads) if (t.type === 11) t.archived ??= s.now += 1000;
    }
    await e.run(done ? NEW : ALL);
    const missing = e.missing(), again = done ? (await e.run(NEW)).ids.length : 0;
    e.close();
    return { missing, again, log, clean };
}

(async () => {
    await named();
    const runs = Number(process.argv[2] ?? 300);
    let lost = 0, notSettled = 0;
    for (let i = 1; i <= runs; i++) {
        const r = await fuzz(i);
        if (r.missing.length) { if (!lost++) console.log(`     first bad run ${i}: ${r.missing.length} missing, e.g. ${r.missing.slice(0, 3)}\n     ${r.log.join("\n     ")}`); }
        if (r.again && !notSettled++) console.log(`     first run that gives messages again: ${i}`);
    }
    check(`${runs} random histories: no message skipped`, !lost, `${lost} runs lost messages`);
    check(`${runs} random histories: an undisturbed export settles everything`, !notSettled, `${notSettled} runs gave messages again`);
    console.log(bad ? `${bad} failed` : "all good");
    process.exit(bad ? 1 : 0);
})();
