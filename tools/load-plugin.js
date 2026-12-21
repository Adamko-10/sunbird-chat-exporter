// Loads the ORIGINAL ChatExporter TypeScript (read only) into Node, with fake Vencord, Discord and
// Electron parts around it, so its real code writes the fixture files the Rust tests compare against.
// Nothing here talks to the internet: Discord's API is answered from the made-up world in world.js.
"use strict";
const fs = require("fs");
const path = require("path");
const crypto = require("crypto");

const PLUGIN = process.env.CHAT_EXPORTER_TS ?? path.resolve(__dirname, "../../vencord-chat-exporter");

/** TypeScript itself isn't installed here, but VS Code ships a copy: find it, or take it from TYPESCRIPT_JS */
function findTypescript() {
    if (process.env.TYPESCRIPT_JS) return process.env.TYPESCRIPT_JS;
    const base = path.join(process.env.LOCALAPPDATA ?? "", "Programs/Microsoft VS Code");
    for (const d of ["", ...fs.readdirSync(base)]) {
        const p = path.join(base, d, "resources/app/extensions/node_modules/typescript/lib/typescript.js");
        if (fs.existsSync(p)) return p;
    }
    throw new Error("no typescript.js found, set TYPESCRIPT_JS");
}
const ts = require(findTypescript());

/** private functions the unit fixtures need; added to the copy in memory, never to the original file */
const EXTRA = {
    "index.tsx": "\nexport const __t = { renderMarkdown, planFiles, fmtSize, safeFileName, avatarUrl, fmtDate, dkDate, jsonPieces, cmpId, shortWhen, countOf, running, keeper, timeFraction };",
    "native.ts": "\nexport const __t = { cleanFileName, allowedUrl };"
};

const compiled = new Map();
function compile(name) {
    if (!compiled.has(name)) {
        const src = fs.readFileSync(path.join(PLUGIN, name), "utf8") + (EXTRA[name] ?? "");
        compiled.set(name, ts.transpileModule(src, {
            fileName: name,
            compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.React, esModuleInterop: true }
        }).outputText);
    }
    return compiled.get(name);
}

/** Date and Intl with a fixed "now" and a fixed system language, so fixtures never change by themselves */
function fakeTime(now, sysLocale) {
    const loc = l => l === undefined || (Array.isArray(l) && !l.length) ? sysLocale : l;
    class FakeDate extends Date {
        constructor(...a) { if (a.length) super(...a); else super(now); }
        static now() { return now; }
        toLocaleString(l, o) { return super.toLocaleString(loc(l), o); }
        toLocaleTimeString(l, o) { return super.toLocaleTimeString(loc(l), o); }
    }
    return { Date: FakeDate, Intl: { DateTimeFormat: function (l, o) { return new Intl.DateTimeFormat(loc(l), o); } } };
}

/**
 * A fresh copy of the plugin. env: now (ms), sysLocale, discordLocale, settings (overrides), world, downloads (folder).
 * Returns the modules plus notes (what /exportchat wrote into the chat) and the command itself.
 */
function loadPlugin(env) {
    const { Date: FDate, Intl: FIntl } = fakeTime(env.now, env.sysLocale);
    const notes = [];
    const toasts = [];
    const stored = env.stored ?? {};
    const world = env.world;
    const modules = {};

    // no real waiting; only the 60-second "download stalled" timer stays real (and never fires here)
    const fastTimeout = (f, ms) => ms >= 60_000 ? setTimeout(f, ms).unref() : setImmediate(f);
    const fastClear = t => { clearTimeout(t); clearImmediate(t); };

    const stubs = {
        "@api/ContextMenu": {},
        "@api/Settings": {
            definePluginSettings: defs => ({
                store: Object.assign(Object.fromEntries(Object.entries(defs).map(([k, d]) =>
                    [k, d.options ? d.options.find(o => o.default).value : d.default])), env.settings)
            })
        },
        "@utils/types": { __esModule: true, default: p => p, OptionType: {} },
        "@api/Commands": { sendBotMessage: (_id, m) => notes.push(m.content) },
        "@api/DataStore": { get: async k => stored[k], set: async (k, v) => { stored[k] = structuredClone(v); } },
        "@utils/web": {},
        "@webpack/common": world ? world.common(env, toasts) : {},
        electron: {
            app: { getPath: () => env.downloads },
            BrowserWindow: {}, dialog: {},
            shell: { showItemInFolder() { } },
            net: { fetch: async (url, init) => world.fetchFile(url, init) }
        },
        crypto, path, "fs/promises": fs.promises
    };
    const files = { "./compat": "compat.ts", "./dateRange": "dateRange.ts", "./fileTypes": "fileTypes.ts", "./links": "links.ts", "./progressBar": "progressBar.ts", "./zipNames": "zipNames.ts", "./zipWriter": "zipWriter.ts", "./native": "native.ts", "./index": "index.tsx" };
    const native = {};
    const req = id => {
        if (stubs[id]) return stubs[id];
        if (modules[id]) return modules[id].exports;
        const file = files[id];
        if (!file) throw new Error(`the plugin wants an unknown module: ${id}`);
        const module = modules[id] = { exports: {} };
        new Function("require", "module", "exports", "Date", "Intl", "setTimeout", "clearTimeout", "setInterval", "VencordNative", "IS_DISCORD_DESKTOP", "React", compile(file))(
            req, module, module.exports, FDate, FIntl, fastTimeout, fastClear, () => ({ unref() { } }), { pluginHelpers: { ChatExporter: native } }, true, {});
        return module.exports;
    };
    const nativeModule = req("./native");
    // Vencord passes an "event" first; the plugin's window side never sees it
    for (const [k, f] of Object.entries(nativeModule)) if (typeof f === "function") native[k] = (...a) => f({}, ...a);
    const index = req("./index");
    return { req, index, native: nativeModule, notes, toasts, stored, plugin: index.default };
}

module.exports = { loadPlugin, fakeTime, compile };
