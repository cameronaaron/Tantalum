// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/restored_tabs_unloaded.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks which restored tabs load at launch, in a packaged Tantalum,
// headless, on a throwaway profile and home folder. The first run opens
// three pages from a local server, "a" and "b" in the background and "c" in
// front, and quits cleanly so the session is saved; the second run restores
// it, and the server records which pages the browser asks for again.
//
// * With TantalumKeepRestoredTabsUnloaded off, Chromium loads every
//   restored tab. That is the control: it shows the harness restores the
//   session at all.
// * With it on, the default, only the tab in front loads.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (ok, what) => {
    console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
    if (!ok) failures++;
};

let requests = [];
const server = createServer((req, res) => {
    const name = req.url.slice(1);
    if (["a", "b", "c"].includes(name)) requests.push(name);
    res.setHeader("content-type", "text/html");
    res.end(`<title>${name}</title>${name}`);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { port: web } = server.address();
const url = (n) => `http://127.0.0.1:${web}/${n}`;

async function launch(profile, home, args) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--headless=new",
            // Keep the login keychain out of it: with HOME elsewhere, macOS
            // can't find it and offers to reset the user's keychain.
            "--use-mock-keychain",
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${port}`,
            "--window-size=1000,700",
            ...args,
        ],
        { stdio: "ignore", env: { ...process.env, HOME: home } },
    );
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
    const send = (method, params = {}) =>
        new Promise((r) => {
            const i = ++id;
            pending.set(i, r);
            ws.send(JSON.stringify({ id: i, method, params }));
        });
    const exited = new Promise((r) => browser.once("exit", r));
    return { browser, send, ws, exited };
}

// Returns the pages requested by the second, restoring run.
async function restore(args) {
    const profile = mkdtempSync(join(tmpdir(), "tantalum-restore-"));
    const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
    try {
        // "c" is the first tab and the one in front. A restored window starts
        // empty, so the first tab is briefly active while the others are added.
        // A headless window counts as visible, so that tab would load even if
        // another ends up in front. A real window stays hidden until the front
        // tab is chosen, which headless can't show.
        let b = await launch(profile, home, [url("c")]);
        await sleep(1500);
        for (const n of ["a", "b"]) {
            await b.send("Target.createTarget", {
                url: url(n),
                background: true,
            });
            await sleep(1500);
        }
        await sleep(3000);
        const pages = (
            await b.send("Target.getTargets")
        ).result.targetInfos.filter((t) => t.type === "page");
        const tabs = [];
        for (const t of pages) {
            const w = await b.send("Browser.getWindowForTarget", {
                targetId: t.targetId,
            });
            tabs.push(`${t.title}@${w.result?.windowId}`);
        }
        await b.send("Browser.close");
        await Promise.race([b.exited, sleep(10000)]);
        b.browser.kill();
        requests = [];
        b = await launch(profile, home, ["--restore-last-session", ...args]);
        await sleep(10000);
        const restored = (await b.send("Target.getTargets")).result.targetInfos
            .filter((t) => t.type === "page")
            .map((t) => t.url.split("/").pop());
        b.ws.close();
        b.browser.kill();
        await Promise.race([b.exited, sleep(5000)]);
        return { first: tabs, restored, loaded: [...new Set(requests)].sort() };
    } finally {
        rmSync(profile, { recursive: true, force: true });
        rmSync(home, { recursive: true, force: true });
    }
}

let r = await restore(["--disable-features=TantalumKeepRestoredTabsUnloaded"]);
check(
    ["a", "b", "c"].every((n) => r.loaded.includes(n)),
    `switched off: every restored tab loads (control) ${JSON.stringify(r)}`,
);
r = await restore([]);
check(
    ["a", "b", "c"].every((n) => r.restored.includes(n)) &&
        r.loaded.join() === "c",
    `on by default: the three tabs come back, only the front one loads ${JSON.stringify(r)}`,
);

server.close();
console.log(failures ? `${failures} failed` : "all ok");
process.exit(failures ? 1 : 0);
