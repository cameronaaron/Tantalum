// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks that a profile's container list decides which containers exist.
// Launches Tantalum headless on a profile whose list adds "Travel", renames
// Work to "Office" and drops Personal, then on one with an empty list.
//
//   node macos/tests/container_list.mjs ["work/test-dist/Tantalum Test.app"]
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
const profile = mkdtempSync(join(tmpdir(), "tantalum-container-list-"));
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
setPrefs((p) => {
    // Each launch starts fresh, so no earlier tab reloads and sets cookies.
    p.session = { restore_on_startup: 5 };
    p.tantalum = {
        containers: [
            { key: "work", name: "Office", colour: 4 },
            { key: "travel", name: "Travel", colour: 5 },
            // Skipped: a bad key, and a second entry for Travel.
            { key: "Bad Key", name: "Bad", colour: 1 },
            { key: "travel", name: "Again", colour: 2 },
        ],
    };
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
const set = JSON.stringify(["jar=set", "set"]);
const empty = JSON.stringify(["", ""]);

try {
    // A renamed container is found by its new name, in any case.
    launch(["--tantalum-container=OFFICE", `${origin}/set?office`]);
    let b = await connect();
    await b.tab(`${origin}/set?office`);
    check(
        existsSync(folder("work")),
        "a renamed container opens by its new name",
    );
    const beside = await b.plainTab(`${origin}/read?beside-office`);
    check(
        (await b.jar(beside)) === empty,
        "a normal tab doesn't see the renamed container's data",
        await b.jar(beside),
    );
    await b.close();

    // An added container opens in a partition of its own.
    launch(["--tantalum-container=travel", `${origin}/set?travel`]);
    b = await connect();
    const travel = await b.tab(`${origin}/set?travel`);
    check(
        (await b.jar(travel)) === set,
        "a tab opens in an added container",
        await b.jar(travel),
    );
    check(
        existsSync(folder("travel")),
        "the added container keeps its data in its own folder",
    );
    const plain = await b.plainTab(`${origin}/read?plain`);
    check(
        (await b.jar(plain)) === empty,
        "a normal tab doesn't see the added container's data",
        await b.jar(plain),
    );

    // Clear Browsing Data, as the Settings dialog runs it, reaches it.
    const settings = await b.plainTab("chrome://settings/clearBrowserData");
    await sleep(1000);
    const cleared = await b.evaluate(
        settings,
        `(async () => {
            const { sendWithPromise } = await import(
                "chrome://resources/js/cr.js");
            await sendWithPromise("initializeClearBrowsingData");
            await sendWithPromise(
                "clearBrowsingData", ["browser.clear_data.cookies"], 4);
            return "cleared";
        })()`,
    );
    check(cleared === "cleared", "Clear Browsing Data ran", cleared);
    await b.send("Page.navigate", { url: `${origin}/read?cleared` }, travel);
    await sleep(1500);
    check(
        (await b.jar(travel)) === empty,
        "Clear Browsing Data clears an added container",
        await b.jar(travel),
    );
    await b.close();

    // A container the list doesn't have opens outside any container.
    launch(["--tantalum-container=personal", `${origin}/set?personal`]);
    b = await connect();
    await b.tab(`${origin}/set?personal`);
    const after = await b.plainTab(`${origin}/read?after-personal`);
    check(
        (await b.jar(after)) === set,
        "a removed container's tab opens outside any container",
        await b.jar(after),
    );
    check(
        !existsSync(folder("personal")),
        "a removed container gets no folder",
    );
    await b.close();

    // An empty list, then a storage clean-up: nothing crashes, and the
    // folder containers live in is kept.
    setPrefs((p) => {
        p.tantalum.containers = [];
        p.storage_partitions = { should_garbage_collect: true };
    });
    launch([`${origin}/read?empty`]);
    b = await connect();
    await b.tab(`${origin}/read?empty`);
    await sleep(4000);
    await b.close();
    check(
        browser.exitCode === 0,
        "an empty list launches and quits cleanly",
        browser.exitCode,
    );
    check(
        existsSync(domain),
        "the storage clean-up keeps the containers' folder",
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
