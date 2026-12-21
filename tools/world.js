// A made-up Discord server and DMs for the fixtures. Every name, id and message here is invented.
"use strict";

const EPOCH = 1420070400000n;
let serial = 0;
/** a Discord id for a moment in time (the counter keeps ids of the same moment apart) */
const idAt = iso => (((BigInt(Date.parse(iso)) - EPOCH) << 22n) + BigInt(++serial % 4096)).toString();

const GUILD = { id: idAt("2025-02-01T10:00:00Z"), name: "Paper Lantern Club" };
const U = {
    fox: { id: idAt("2019-03-02T08:00:00Z"), username: "marigold_fox", global_name: "Marigold <3", discriminator: "0", avatar: "a_11223344556677889900aabbccddeeff" },
    tin: { id: idAt("2020-07-11T08:00:00Z"), username: "tin_whistle", global_name: null, discriminator: "0", avatar: "99887766554433221100ffeeddccbbaa" },
    kettle: { id: idAt("2017-01-20T08:00:00Z"), username: "old_kettle", global_name: null, discriminator: "4821", avatar: null },
    bot: { id: idAt("2021-05-05T08:00:00Z"), username: "BeaconBot", global_name: null, discriminator: "0042", avatar: null, bot: true },
    gone: { id: idAt("2022-09-09T08:00:00Z"), username: "pebble_left", global_name: "Pebble", discriminator: "0", avatar: null }
};
const ROLE = { id: idAt("2025-02-02T10:00:00Z"), name: "Lamp & Wick" };

const CAT = idAt("2025-02-01T10:00:01Z");
const ch = (type, name, position, extra = {}) => ({ id: idAt("2025-02-01T10:00:02Z"), type, name, position, guild_id: GUILD.id, parent_id: null, topic: null, ...extra });
const C = {
    category: { id: CAT, type: 4, name: "Workshop", position: 1, guild_id: GUILD.id, parent_id: null },
    general: ch(0, "general", 0, { topic: "Talk about <lanterns> & paper" }),
    news: ch(5, "📢・news", 1),
    voice: ch(2, "Kitchen Table", 0),
    build: ch(0, "build-log", 3, { parent_id: CAT }),
    forum: ch(15, "questions", 4, { parent_id: CAT }),
    empty: ch(0, "quiet-corner", 5, { parent_id: CAT }),
    secret: ch(0, "committee", 6, { parent_id: CAT }),
    locked: ch(0, "half-locked", 7, { parent_id: CAT })
};
const th = (parent, type, name, when, extra = {}) => ({ id: idAt(when), type, name, parent_id: parent.id, guild_id: GUILD.id, ...extra });
const T = {
    glue: th(C.general, 11, "which glue?", "2026-08-20T09:00:00Z"),
    post: th(C.forum, 11, "How do I fold a star", "2026-07-01T09:00:00Z"),
    old: th(C.forum, 11, "Old: rice paper", "2025-05-01T09:00:00Z", { thread_metadata: { archived: true, archive_timestamp: "2025-06-10T00:00:00.000000+00:00" } }),
    priv: th(C.general, 12, "surprise party", "2026-08-01T09:00:00Z"),
    privOld: th(C.general, 12, "not for you", "2026-08-02T09:00:00Z")
};
const DM = { id: idAt("2024-04-04T10:00:00Z"), type: 1, name: "", guild_id: null, recipients: [U.fox.id] };
const GROUP = { id: idAt("2024-05-05T10:00:00Z"), type: 3, name: "", guild_id: null, recipients: [U.fox.id, U.kettle.id, U.gone.id] };

const messages = {};
const files = {};
/** a message as Discord's API sends it (with fields the exporter doesn't use, which JSON must keep) */
function say(channel, author, when, content, extra = {}) {
    const m = {
        type: 0, content, mentions: [], mention_roles: [], attachments: [], embeds: [],
        timestamp: new Date(Date.parse(when)).toISOString().replace("Z", "000+00:00"), edited_timestamp: null, flags: 0, components: [],
        id: idAt(when), channel_id: channel.id, author: author && { ...author }, pinned: false, mention_everyone: false, tts: false, ...extra
    };
    (messages[channel.id] ??= []).push(m);
    return m;
}
/** an uploaded file; body null = Discord's file server answers with that status instead */
function att(name, body, extra = {}, status = 200) {
    const id = idAt("2026-09-01T00:00:00Z");
    const url = `https://cdn.discordapp.com/attachments/1/${id}/${encodeURIComponent(name)}?ex=1&is=2&hm=3`;
    files[url] = { status, body: body ?? "" };
    return { id, filename: name, size: Buffer.byteLength(body ?? ""), url, proxy_url: url.replace("cdn.discordapp.com", "media.discordapp.net"), ...extra };
}
const PNG = { content_type: "image/png", width: 640, height: 480 };

// ---- #general: a bit of everything ----
const g = C.general;
const first = say(g, U.fox, "2026-09-14T08:00:00.120Z", "Morning! **Bold**, *thin*, __under__, ~~gone~~ and ||secret||");
say(g, U.fox, "2026-09-14T08:02:00Z", "second one, grouped\nwith a line\n> quoted words\n# Big\n-# tiny", { edited_timestamp: "2026-09-14T08:03:00.000000+00:00" });
say(g, U.fox, "2026-09-14T08:09:00.001Z", "not grouped anymore? <@" + U.tin.id + "> <@!" + U.gone.id + "> <@" + U.fox.id + "> <@&" + ROLE.id + "> <#" + C.build.id + "> <#123> <t:1789372800:R>", { mentions: [{ ...U.tin }] });
say(g, U.kettle, "2026-09-14T21:59:59Z", "links: https://example.com/a. (see https://example.org/wiki/Foo_(bar)) and <https://example.net/x?y=1&z=2>");
say(g, U.bot, "2026-09-15T00:00:00Z", "", {
    embeds: [{
        type: "rich", title: "Build #12", url: "https://ci.example.com/12", description: "All **green**, see https://ci.example.com/12/log", color: 65280,
        author: { name: "CI & co", url: "https://ci.example.com" }, footer: { text: "footer https://foot.example.com" },
        fields: [{ name: "Time", value: "3m `12`s", inline: true }, { name: "", value: "https://field.example.com/1" }],
        thumbnail: { url: "https://img.example.com/t.png", proxy_url: "https://proxy.example.com/t.png", width: 1, height: 1 }
    }, { type: "image", url: "https://img.example.com/i.png", thumbnail: { url: "https://img.example.com/i.png" } },
    { type: "gifv", url: "https://gif.example.com/v", video: { url: "https://gif.example.com/v.mp4" }, thumbnail: { url: "https://gif.example.com/v.png" } }],
    components: [{ type: 1, components: [{ type: 2, style: 5, label: "Open", url: "https://button.example.com/go" }, { type: 2, style: 1, custom_id: "x" }] }]
});
say(g, U.tin, "2026-09-15T09:00:00Z", "", { attachments: [att("lantern (1).png", "PNG-lantern", PNG), att("Zażółć gęślą.pdf", "pdf body", { content_type: "application/pdf" })] });
say(g, U.fox, "2026-09-15T09:01:00Z", "same picture", { attachments: [att("lantern (1).png", "PNG-lantern", PNG)] });
say(g, U.fox, "2026-09-15T09:02:00Z", "clip and a missing one", { attachments: [att("clip.mp4", "video-bytes-here", { content_type: "video/mp4", duration_secs: 3.25, waveform: "AAAA" }), att("lost.zip", null, { size: 1536 }, 404)] });
say(g, U.kettle, "2026-09-15T09:03:00Z", "answering", { type: 19, message_reference: { message_id: first.id }, referenced_message: { id: first.id, content: "Morning! " + "x".repeat(110) + "🏮🏮", author: { ...U.fox }, attachments: [] } });
say(g, U.kettle, "2026-09-15T09:04:00Z", "answering a ghost", { type: 19, referenced_message: null });
say(g, U.gone, "2026-09-15T10:00:00Z", "", { type: 7 });
say(g, U.fox, "2026-09-15T10:01:00Z", "", { type: 6 });
say(g, U.fox, "2026-09-15T10:02:00Z", "which glue?", { type: 18 });
say(g, U.tin, "2026-09-15T11:00:00Z", "", {
    message_snapshots: [{ message: { content: "forwarded text https://fwd.example.com/a_b", embeds: [], attachments: [att("fwd.txt", "forwarded file", { content_type: "text/plain; charset=utf-8" })], mentions: [], timestamp: "2026-09-01T00:00:00.000000+00:00" } }]
});
say(g, U.tin, "2026-09-15T12:00:00Z", "stickers + reactions <a:wave_hi:111222333444555666> <:lamp:111222333444555667>", {
    pinned: true,
    sticker_items: [{ id: "900", name: "Wave \"hi\"", format_type: 1 }, { id: "901", name: "gif", format_type: 4 }, { id: "902", name: "lottie", format_type: 3 }],
    reactions: [{ emoji: { id: null, name: "🏮" }, count: 3 }, { emoji: { id: "111222333444555667", name: "lamp", animated: false }, count: 1 }, { emoji: { id: "111222333444555668", name: null, animated: true }, count: 2 }]
});
say(g, U.fox, "2026-09-15T12:30:00Z", "", {
    poll: { question: { text: "Red or gold?" }, answers: [{ answer_id: 1, poll_media: { text: "Red" } }, { answer_id: 2, poll_media: { text: "Gold & more" } }], results: { is_finalized: false, answer_counts: [{ id: 2, count: 4, me_voted: false }] } }
});
say(g, U.fox, "2026-09-15T12:31:00Z", "```js\nconst a = 1 < 2;\n```\nand `in <b> line`, [masked](https://masked.example.com/p) **https://bold.example.com**");
say(g, U.tin, "2026-10-25T00:30:00Z", "before the clocks change");
say(g, U.tin, "2026-10-25T01:30:00Z", "after the clocks change, https://example.com/a again, https://late.example.com");
// ---- #news: more than one page of 100 ----
const WORDS = ["paper", "wick", "fold", "glue", "red", "gold", "bamboo", "string", "candle", "wind"];
let seed = 7;
const rnd = n => (seed = (seed * 48271) % 2147483647) % n;
for (let i = 0; i < 230; i++) {
    const who = [U.fox, U.tin, U.kettle][rnd(3)];
    const when = new Date(Date.UTC(2026, 9, 1, 6, 0, 0) + i * 3_600_000 + rnd(900) * 1000).toISOString();
    const text = Array.from({ length: 1 + rnd(6) }, () => WORDS[rnd(10)]).join(" ") + (i % 9 === 0 ? ` https://news.example.com/${i % 27}` : "");
    say(C.news, who, when, text, i % 40 === 0 ? { attachments: [att(`page ${i}.txt`, `page ${i}`, { content_type: "text/plain" })] } : {});
}
say(C.voice, U.tin, "2026-09-20T18:00:00Z", "voice chat text");
say(C.build, U.fox, "2026-09-18T07:00:00Z", "day one", { attachments: [att("CON.txt", "reserved name"), att("noext", "no extension")] });
say(C.build, U.kettle, "2026-10-05T07:00:00Z", "day two https://example.com/a https://example.com/b");
say(C.locked, U.fox, "2026-10-05T08:00:00Z", "nobody reads this");
say(T.glue, U.tin, "2026-08-20T09:05:00Z", "wheat paste");
say(T.post, U.kettle, "2026-07-01T09:01:00Z", "like this:", { attachments: [att("star.webp", "webp star", { content_type: "image/webp" })] });
say(T.old, U.gone, "2025-05-01T09:05:00Z", "old thread message");
say(T.priv, U.fox, "2026-08-01T09:30:00Z", "cake");
say(DM, U.fox, "2026-11-01T10:00:00Z", "hey you");
say(DM, U.tin, "2026-11-01T10:01:00Z", "hey https://dm.example.com/x");
say(GROUP, U.kettle, "2026-11-02T10:00:00Z", "", { type: 1, mentions: [{ ...U.gone }] });
say(GROUP, U.gone, "2026-11-02T10:01:00Z", "", { type: 2, mentions: [{ ...U.gone }] });
say(GROUP, U.fox, "2026-11-02T10:02:00Z", "The Folders", { type: 4 });
say(GROUP, U.fox, "2026-11-02T10:03:00Z", "", { type: 3 });

for (const c of [...Object.values(C), ...Object.values(T), DM, GROUP]) {
    if (c.type === 4 || c.type === 15) continue;
    c.last_message_id = messages[c.id]?.at(-1).id ?? null;
}

// ---- posted after the first export of a scenario, for since_last ----
const saved = messages[g.id].length;
say(g, U.tin, "2026-12-01T18:00:00Z", "new since then https://later.example.com/1", { attachments: [att("late.gif", "gif!", { content_type: "image/gif" })] });
say(g, U.kettle, "2026-12-01T19:00:00Z", "also new");
const later = messages[g.id].splice(saved);

const data = {
    later,
    guild: GUILD, users: [U.fox, U.tin, U.kettle], roles: [ROLE], channels: Object.values(C), threads: Object.values(T), dms: [DM, GROUP],
    loaded: { [C.general.id]: [T.priv.id] },
    active: [T.glue.id, T.post.id, T.privOld.id],
    archived: { [C.forum.id]: [T.old.id] },
    unreadable: [C.secret.id], forbidden: [C.locked.id], messages, files
};

/** the world as the plugin sees it: Discord's stores and API, answered from the data above */
function makeWorld(extraMessages = []) {
    const all = [...data.channels, ...data.threads, ...data.dms];
    const byId = id => all.find(c => c.id === id);
    const list = id => [...(messages[id] ?? []), ...extraMessages.filter(m => m.channel_id === id)];
    const store = c => c && ({ ...c, lastMessageId: list(c.id).at(-1)?.id ?? c.last_message_id });
    const fail = (status, message) => Promise.reject({ status, body: { message } });
    let hiccup = 0;
    const get = ({ url, query }) => {
        let m;
        if ((m = /^\/channels\/(\d+)\/messages$/.exec(url))) {
            if (data.forbidden.includes(m[1])) return fail(403, "Missing Access");
            // now and then a rate limit or a server hiccup, which must not change the export
            if (++hiccup % 5 === 0) return Promise.reject({ status: 429, body: { retry_after: 0.1 } });
            if (hiccup % 7 === 0) return fail(502, "Bad Gateway");
            const before = query.before && BigInt(query.before);
            const page = list(m[1]).filter(x => !before || BigInt(x.id) < before).reverse().slice(0, query.limit);
            return Promise.resolve({ body: structuredClone(page) });
        }
        if (/\/threads\/active$/.test(url)) return Promise.resolve({ body: { threads: data.active.map(byId), members: [] } });
        if ((m = /^\/channels\/(\d+)\/threads\/archived\/public$/.exec(url)))
            return Promise.resolve({ body: { threads: (data.archived[m[1]] ?? []).map(byId), has_more: false } });
        return fail(404, "Unknown");
    };
    return {
        common: (env, toasts) => ({
            RestAPI: { get },
            ChannelStore: {
                getChannel: id => store(byId(id)),
                getMutableGuildChannelsForGuild: () => Object.fromEntries(data.channels.map(c => [c.id, store(c)])),
                getAllThreadsForParent: id => (data.loaded[id] ?? []).map(t => store(byId(t)))
            },
            UserStore: { getUser: id => { const u = data.users.find(x => x.id === id); return u && { ...u, globalName: u.global_name, global_name: undefined }; } },
            GuildStore: { getGuild: id => id === GUILD.id ? { ...GUILD } : undefined },
            GuildRoleStore: { getRole: (_g, id) => data.roles.find(r => r.id === id) },
            LocaleStore: { locale: env.discordLocale },
            PermissionStore: { can: (_bit, c) => !data.unreadable.includes(c.id) },
            Menu: { MenuItem: "item", MenuSeparator: "separator" },
            showToast: t => toasts.push(t.text)
        }),
        fetchFile: async url => {
            const f = data.files[url];
            return f ? new Response(f.status === 200 ? f.body : "", { status: f.status }) : new Response("", { status: 404 });
        },
        channel: id => store(byId(id))
    };
}

module.exports = { data, makeWorld, say, idAt, C, T, U, DM, GROUP, GUILD, messages };
