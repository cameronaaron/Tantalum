// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks Settings > Tantalum > Containers: adds, renames and recolours
// containers through the page, checks what the browser refuses, then opens
// a tab in the new container.
//
//   node macos/tests/container_settings.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import {
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    rmSync,
    writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let failures = 0;
const check = (ok, what, detail) => {
    console.log(
        `${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`,
    );
    if (!ok) failures++;
};

// /set sets a cookie and localStorage; /read sets nothing.
const server = createServer((req, res) => {
    const headers = { "content-type": "text/html" };
    if (req.url.startsWith("/set"))
        headers["set-cookie"] = "jar=set; Path=/; Max-Age=3600";
    res.writeHead(200, headers);
    res.end(
        `<title>${req.url}</title>` +
            (req.url.startsWith("/set")
                ? "<script>localStorage.jar='set'</script>"
                : ""),
    );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

const port = 9300 + Math.floor(Math.random() * 600);
const profile = mkdtempSync(join(tmpdir(), "tantalum-container-settings-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
const prefsFile = join(profile, "Default", "Preferences");
const domain = join(profile, "Default", "Storage", "ext", "tantalum-container");
// A container's folder is named for the first 6 bytes of its key's SHA-256.
const folder = (key) =>
    join(
        domain,
        createHash("sha256")
            .update(key)
            .digest()
            .subarray(0, 6)
            .toString("hex")
            .toUpperCase(),
    );
const setPrefs = (update) => {
    const prefs = existsSync(prefsFile)
        ? JSON.parse(readFileSync(prefsFile, "utf8"))
        : {};
    update(prefs);
    writeFileSync(prefsFile, JSON.stringify(prefs));
};
mkdirSync(join(profile, "Default"));
// Each launch starts fresh, so no earlier tab reloads and sets cookies.
setPrefs((p) => {
    p.session = { restore_on_startup: 5 };
});

let browser;
const launch = (extra) => {
    browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--headless=new",
            // Keep the login keychain out of it: with HOME elsewhere, macOS
            // can't find it and offers to reset the user's keychain.
            "--use-mock-keychain",
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${port}`,
            ...extra,
        ],
        { stdio: "ignore", env: { ...process.env, HOME: home } },
    );
};

// Connects to the browser's DevTools endpoint and returns small helpers.
async function connect() {
    let version;
    for (let i = 0; i < 60 && !version; i++) {
        await sleep(500);
        version = await fetch(`http://127.0.0.1:${port}/json/version`).then(
            (r) => r.json(),
            () => undefined,
        );
    }
    if (!version)
        throw new Error("the browser never opened its debugging port");
    const ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((r) => ws.addEventListener("open", r));
    let id = 0;
    const pending = new Map();
    ws.addEventListener("message", (m) => {
        const msg = JSON.parse(m.data);
        if (msg.id && pending.has(msg.id)) {
            pending.get(msg.id)(msg);
            pending.delete(msg.id);
        }
    });
    const send = (method, params = {}, sessionId) =>
        new Promise((r) => {
            const i = ++id;
            pending.set(i, r);
            ws.send(JSON.stringify({ id: i, method, params, sessionId }));
        });
    const attach = async (targetId) =>
        (await send("Target.attachToTarget", { targetId, flatten: true }))
            .result.sessionId;
    const evaluate = async (sessionId, expression) =>
        (
            await send(
                "Runtime.evaluate",
                { expression, returnByValue: true, awaitPromise: true },
                sessionId,
            )
        ).result?.result?.value;
    const jar = (sessionId) =>
        evaluate(
            sessionId,
            "JSON.stringify([document.cookie, localStorage.jar ?? ''])",
        );
    // The tab showing `url`, attached.
    const tab = async (url) => {
        for (let i = 0; i < 20; i++) {
            const page = (
                await send("Target.getTargets")
            ).result.targetInfos.find((t) => t.url === url);
            if (page) {
                const s = await attach(page.targetId);
                await sleep(1000);
                return s;
            }
            await sleep(500);
        }
        throw new Error(`${url} never opened`);
    };
    const plainTab = async (url) => {
        const t = await send("Target.createTarget", { url });
        await sleep(1500);
        return attach(t.result.targetId);
    };
    const close = async () => {
        await send("Browser.close");
        await new Promise((r) => browser.once("exit", r));
    };
    return { send, evaluate, jar, tab, plainTab, close };
}

// Finds elements through every shadow root of the Settings page.
const DEEP = `
    const all = (root, sel, out = []) => {
        root.querySelectorAll(sel).forEach((e) => out.push(e));
        root.querySelectorAll('*').forEach(
            (e) => e.shadowRoot && all(e.shadowRoot, sel, out));
        return out;
    };
    const one = (sel) => all(document, sel)[0];
    const rows = () => all(document, '#containers .container').map((r) => [
        r.querySelector('.flex').textContent.trim(),
        getComputedStyle(r.querySelector('.swatch'))
            .getPropertyValue('--swatch').trim(),
    ]);
    const type = (text) => {
        const input = one('#containerName').shadowRoot.querySelector('input');
        input.value = text;
        input.dispatchEvent(new Event('input', { bubbles: true }));
    };
    const settle = () => new Promise((r) => setTimeout(r, 400));
`;
const set = JSON.stringify(["jar=set", "set"]);
const empty = JSON.stringify(["", ""]);

try {
    launch([]);
    let b = await connect();
    const page = await b.plainTab("chrome://settings/tantalum");
    // A message the browser doesn't answer would hang the page script.
    const run = (code) =>
        Promise.race([
            b.evaluate(page, `(async () => { ${DEEP} ${code} })()`),
            sleep(15000).then(() => "timed out"),
        ]);
    let shown;
    for (let i = 0; i < 20; i++) {
        shown = await run("return rows();");
        if (shown?.length) break;
        await sleep(500);
    }
    check(
        JSON.stringify(shown?.map((r) => r[0])) ===
            JSON.stringify(["Personal", "Work", "Banking", "Shopping"]),
        "Settings lists the four containers a profile starts with",
        shown,
    );

    // Add one through the page: the name, a colour, Save.
    const added = await run(`
        one('#addContainer').click(); await settle();
        type('Travel'); await settle();
        one('#containerEditor [data-colour="5"]').click(); await settle();
        one('#saveContainer').click(); await settle(); await settle();
        return rows();`);
    check(
        JSON.stringify([].concat(added ?? []).at(-1)) ===
            JSON.stringify(["Travel", "#0d9488"]),
        "Add container saves its name and colour",
        added,
    );

    // A name another container has can't be saved, in any case.
    const duplicate = await run(`
        one('#addContainer').click(); await settle();
        type('  work '); await settle();
        const r = [one('#saveContainer').disabled,
                   one('#containerName').invalid];
        one('#cancelContainer').click(); await settle();
        return r.concat([!!one('#containerEditor')]);`);
    check(
        JSON.stringify(duplicate) === JSON.stringify([true, true, false]),
        "a name already taken can't be saved, and Cancel closes the editor",
        duplicate,
    );

    // Rename and recolour Work.
    const renamed = await run(`
        one('cr-icon-button[data-key="work"]').click(); await settle();
        type('Office'); await settle();
        one('#containerEditor [data-colour="4"]').click(); await settle();
        one('#saveContainer').click(); await settle(); await settle();
        return rows();`);
    check(
        JSON.stringify(renamed?.[1]) === JSON.stringify(["Office", "#9333ea"]),
        "editing a container renames and recolours it",
        renamed,
    );

    // The browser checks every change itself, not just the page.
    const rejected = await run(`
        const { sendWithPromise } = await import('chrome://resources/js/cr.js');
        const tryIt = (...a) => sendWithPromise('tantalumSaveContainer', ...a)
            .then(() => 'saved', (e) => e);
        return [
            await tryIt('', 'OFFICE', 0),
            await tryIt('', '   ', 0),
            await tryIt('', 'x'.repeat(41), 0),
            await tryIt('', 'Colourless', 8),
            await tryIt('nosuchkey', 'Ghost', 0),
        ];`);
    check(
        JSON.stringify(rejected) ===
            JSON.stringify([
                "taken",
                "invalid",
                "invalid",
                "invalid",
                "unknown",
            ]),
        "the browser refuses a taken, empty, long or unknown container",
        rejected,
    );

    // Up to eight; then Add container gives way to a note.
    const full = await run(`
        const { sendWithPromise } = await import('chrome://resources/js/cr.js');
        for (const n of ['Six', 'Seven', 'Eight'])
            await sendWithPromise('tantalumSaveContainer', '', n, 1);
        const ninth = await sendWithPromise(
            'tantalumSaveContainer', '', 'Nine', 1).then(() => 'saved', (e) => e);
        return ninth;`);
    check(full === "full", "a ninth container is refused", full);
    // Reload so the page shows what the browser has.
    await b.evaluate(page, "location.reload(), 1");
    await sleep(2000);
    const fullPage = await run(`
        for (let i = 0; i < 20 && !rows().length; i++) await settle();
        return [rows().length, !!one('#addContainer'),
                one('#containersFull')?.textContent.trim()];`);
    check(
        JSON.stringify(fullPage) ===
            JSON.stringify([8, false, "You can have up to 8 containers."]),
        "with eight containers the page says so instead of offering Add",
        fullPage,
    );
    const keys = await run(`
        const { sendWithPromise } = await import('chrome://resources/js/cr.js');
        return (await sendWithPromise('tantalumGetContainers')).containers;`);
    const travelKey = []
        .concat(keys ?? [])
        .find((c) => c.name === "Travel")?.key;
    check(
        /^c[0-9a-f]{12}$/.test(travelKey ?? ""),
        "a new container gets a key of its own",
        travelKey,
    );
    await b.close();

    // The new container works, by the name it was given.
    launch(["--tantalum-container=travel", `${origin}/set?travel`]);
    b = await connect();
    const travel = await b.tab(`${origin}/set?travel`);
    check(
        (await b.jar(travel)) === set && existsSync(folder(travelKey)),
        "a tab opens in the added container, in its own folder",
        await b.jar(travel),
    );
    const plain = await b.plainTab(`${origin}/read?plain`);
    check(
        (await b.jar(plain)) === empty,
        "a normal tab doesn't see the added container's data",
        await b.jar(plain),
    );
    await b.close();
    const stored = JSON.parse(
        readFileSync(prefsFile, "utf8"),
    ).tantalum?.containers?.find((c) => c.key === "work");
    check(
        stored?.name === "Office" && stored?.colour === 4,
        "the rename is saved with the profile",
        stored,
    );
} finally {
    browser?.kill();
    server.close();
    await sleep(1000);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}

console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
