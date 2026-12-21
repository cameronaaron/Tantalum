// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks deleting a container from Settings > Tantalum: it asks first,
// closes the container's tabs, erases its cookies and removes its folder at
// the next launch, and leaves other containers alone.
//
//   node macos/tests/container_delete.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22.5 or later (node:sqlite).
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
import { DatabaseSync } from "node:sqlite";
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
const profile = mkdtempSync(join(tmpdir(), "tantalum-container-delete-"));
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
// Rows of a container's cookie jar, read once the browser has quit.
const cookies = (key) => {
    const file = join(folder(key), "Cookies");
    if (!existsSync(file)) return "no Cookies file";
    const db = new DatabaseSync(file, { readOnly: true });
    const n = db.prepare("SELECT COUNT(*) AS n FROM cookies").get().n;
    db.close();
    return n;
};

try {
    // Data in Shopping, then in Work.
    launch(["--tantalum-container=shopping", `${origin}/set?shopping`]);
    let b = await connect();
    await b.tab(`${origin}/set?shopping`);
    await b.close();
    launch(["--tantalum-container=work", `${origin}/set?work`]);
    b = await connect();
    await b.tab(`${origin}/set?work`);
    const page = await b.plainTab("chrome://settings/tantalum");
    const run = (code) =>
        Promise.race([
            b.evaluate(page, `(async () => { ${DEEP} ${code} })()`),
            sleep(15000).then(() => "timed out"),
        ]);
    for (let i = 0; i < 20; i++) {
        if ((await run("return rows().length;")) > 0) break;
        await sleep(500);
    }

    // Delete asks first, then deletes.
    const confirm = await run(`
        one('cr-icon-button[data-key="work"]').click(); await settle();
        one('#deleteContainer').click(); await settle();
        return [one('#deleteConfirm')?.textContent.trim(),
                one('#saveContainer').hidden];`);
    check(
        JSON.stringify(confirm) ===
            JSON.stringify([
                "Deleting Work closes its tabs and erases its cookies and site data. History and bookmarks stay.",
                true,
            ]),
        "Delete asks before deleting",
        confirm,
    );
    const after = await run(`
        one('#confirmDelete').click();
        for (let i = 0; i < 20 && rows().length !== 3; i++) await settle();
        return [rows().map((r) => r[0]), !!one('#containerEditor')];`);
    check(
        JSON.stringify(after) ===
            JSON.stringify([["Personal", "Banking", "Shopping"], false]),
        "the deleted container leaves the list",
        after,
    );
    const left = (await b.send("Target.getTargets")).result.targetInfos.filter(
        (t) => t.url.startsWith(`${origin}/set?work`),
    );
    check(left.length === 0, "its tabs are closed", left);
    const unknown = await run(`
        const { sendWithPromise } = await import('chrome://resources/js/cr.js');
        return sendWithPromise('tantalumDeleteContainer', 'work')
            .then(() => 'deleted', (e) => e);`);
    check(unknown === "unknown", "a container can't be deleted twice", unknown);
    await b.close();

    check(cookies("work") === 0, "its cookies are erased", cookies("work"));
    check(
        cookies("shopping") > 0,
        "another container's cookies stay",
        cookies("shopping"),
    );

    // The emptied folder goes at the next launch; Shopping's stays.
    launch([]);
    b = await connect();
    await sleep(3000);
    await b.close();
    check(!existsSync(folder("work")), "its folder goes at the next launch");
    check(existsSync(folder("shopping")), "another container's folder stays");
} finally {
    browser?.kill();
    server.close();
    await sleep(1000);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}

console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
