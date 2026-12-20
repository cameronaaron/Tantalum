// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/split_click.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks which click modifiers open a link in split view, in a packaged
// Tantalum, headless, on throwaway profiles and home folders. Clicks are real
// input events sent over the DevTools protocol, so Blink treats them as the
// user's own (a script's synthesized click can't open a split). Whether a tab
// is split is read from Chromium's Tab Search page, which reports it.
//
// * Option-Shift-click opens the link in split view beside the page
//   (TantalumOptionShiftClickSplitView, on by default).
// * Command-Option-click does too. It uses Chromium's own split control,
//   which also shows that split view works in this harness at all.
// * Shift-click still opens a window, not a split.
// * With the feature off, Option-Shift-click is Shift-click again.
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

// "/source" is a page that is one big link to "/target".
const server = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    const name = req.url.slice(1);
    res.end(
        name === "source"
            ? `<title>source</title><a href="/target" style="display:block;position:fixed;inset:0">target</a>`
            : `<title>${name}</title>${name}`,
    );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { port: web } = server.address();

// Modifier bits of Input.dispatchMouseEvent.
const ALT = 1;
const META = 4;
const SHIFT = 8;

// Opens the source page, clicks its link with `modifiers`, and returns the
// open tabs as { title, split } plus the number of browser windows.
async function clickWith(args, modifiers) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-split-"));
    const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--headless=new",
            // Keep the login keychain out of it: with HOME elsewhere, macOS
            // can't find it and offers to reset the user's keychain.
            "--use-mock-keychain",
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${port}`,
            "--window-size=1200,800",
            ...args,
            `http://127.0.0.1:${web}/source`,
        ],
        { stdio: "ignore", env: { ...process.env, HOME: home } },
    );
    try {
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
        const targets = async () =>
            (await send("Target.getTargets")).result.targetInfos.filter(
                (t) => t.type === "page",
            );
        let source;
        for (let i = 0; i < 40 && !source; i++) {
            await sleep(250);
            source = (await targets()).find((t) => t.title === "source");
        }
        if (!source) throw new Error("the source page never loaded");
        const { sessionId } = (
            await send("Target.attachToTarget", {
                targetId: source.targetId,
                flatten: true,
            })
        ).result;
        for (const type of ["mousePressed", "mouseReleased"]) {
            await send(
                "Input.dispatchMouseEvent",
                {
                    type,
                    x: 300,
                    y: 300,
                    button: "left",
                    clickCount: 1,
                    modifiers,
                },
                sessionId,
            );
        }
        await sleep(3000);
        const windows = new Set();
        for (const t of await targets()) {
            const w = await send("Browser.getWindowForTarget", {
                targetId: t.targetId,
            });
            if (w.result) windows.add(w.result.windowId);
        }
        // Tab Search's own data, from its page opened as a background tab.
        const { targetId } = (
            await send("Target.createTarget", {
                url: "chrome://tab-search.top-chrome/",
                background: true,
            })
        ).result;
        const search = (
            await send("Target.attachToTarget", { targetId, flatten: true })
        ).result.sessionId;
        await sleep(2000);
        const r = await send(
            "Runtime.evaluate",
            {
                expression: `(async () => {
                    const m = await import("chrome://tab-search.top-chrome/tab_search.js");
                    const { profileData: d } = await m.browserProxyFactory.getInstance().handler.getProfileData();
                    return d.windows.flatMap((w) => w.tabs).map((t) => ({ title: t.title, split: t.split }));
                })()`,
                awaitPromise: true,
                returnByValue: true,
            },
            search,
        );
        ws.close();
        const tabs = (r.result?.result?.value ?? []).filter(
            (t) => !/Tab Search/i.test(t.title),
        );
        return { tabs, windows: windows.size };
    } finally {
        browser.kill();
        await sleep(500);
        rmSync(profile, { recursive: true, force: true });
        rmSync(home, { recursive: true, force: true });
    }
}

const split = (tabs, title) =>
    tabs.find((t) => t.title === title)?.split === true;
const show = (r) => JSON.stringify(r);

let r = await clickWith([], META | ALT);
check(
    split(r.tabs, "source") && split(r.tabs, "target"),
    `Command-Option-click splits the page with the link (control) ${show(r)}`,
);

r = await clickWith([], ALT | SHIFT);
check(
    split(r.tabs, "source") && split(r.tabs, "target") && r.windows === 1,
    `Option-Shift-click opens the link in split view in the same window ${show(r)}`,
);

r = await clickWith([], SHIFT);
check(
    r.tabs.some((t) => t.title === "target") && !r.tabs.some((t) => t.split),
    `Shift-click opens the link without a split ${show(r)}`,
);

r = await clickWith(
    ["--disable-features=TantalumOptionShiftClickSplitView"],
    ALT | SHIFT,
);
check(
    r.tabs.some((t) => t.title === "target") && !r.tabs.some((t) => t.split),
    `switched off, Option-Shift-click opens the link without a split ${show(r)}`,
);

server.close();
console.log(failures ? `${failures} failed` : "all ok");
process.exit(failures ? 1 : 0);
