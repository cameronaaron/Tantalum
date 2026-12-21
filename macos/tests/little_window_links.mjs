// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks that a link opened from another app lands in a little window, and
// that it opens in an ordinary window with the switch off. The link is sent
// the way other apps send it, through `open -a`.
//
//   TANTALUM_WINDOW_TESTS=1 node macos/tests/little_window_links.mjs \
//       ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

if (process.env.TANTALUM_WINDOW_TESTS !== "1") {
    console.log("skipped: opens a window; set TANTALUM_WINDOW_TESTS=1");
    process.exit(0);
}

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let failures = 0;
const check = (ok, what, detail) => {
    console.log(
        `${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`,
    );
    if (!ok) failures++;
};

const server = createServer((_, res) => {
    res.setHeader("content-type", "text/html");
    res.end("<title>Linked</title>Linked");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const link = `http://127.0.0.1:${server.address().port}/from-another-app`;

async function connect(url) {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => {
        ws.onopen = resolve;
        ws.onerror = () => reject(new Error(`cannot connect to ${url}`));
    });
    let next = 0;
    const pending = new Map();
    ws.onmessage = (e) => {
        const m = JSON.parse(e.data);
        pending.get(m.id)?.(m);
        pending.delete(m.id);
    };
    const call = (method, params = {}) =>
        new Promise((r) => {
            const n = ++next;
            pending.set(n, r);
            ws.send(JSON.stringify({ id: n, method, params }));
        });
    return { call, close: () => ws.close() };
}

// Opens `link` from outside and returns the bounds of the window it lands in.
async function linkWindow(flags) {
    const cdpPort = 9600 + Math.floor(Math.random() * 300);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-little-links-"));
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--use-mock-keychain",
            "--no-first-run",
            "--no-startup-window",
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${cdpPort}`,
            ...flags,
        ],
        { stdio: "ignore" },
    );
    try {
        await sleep(8000);
        execFileSync("open", ["-g", "-a", app, link]);
        let page;
        for (let i = 0; i < 20 && !page; i++) {
            await sleep(1000);
            const list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`)
                .then((r) => r.json())
                .catch(() => []);
            page = list.find((t) => t.type === "page" && t.url === link);
        }
        if (!page) return undefined;
        const version = await fetch(
            `http://127.0.0.1:${cdpPort}/json/version`,
        ).then((r) => r.json());
        const cdp = await connect(version.webSocketDebuggerUrl);
        const w = await cdp.call("Browser.getWindowForTarget", {
            targetId: page.id,
        });
        cdp.close();
        return w.result?.bounds;
    } finally {
        browser.kill();
        await sleep(1500);
        rmSync(profile, { recursive: true, force: true });
    }
}

// A little window is at most 900 by 640, the size OpenLittleWindow uses.
const isLittle = (b) => b && b.width <= 900 && b.height <= 640;

const on = await linkWindow([]);
check(on !== undefined, "the link opens", on);
check(isLittle(on), "by default it lands in a little window", on);

const off = await linkWindow([
    "--disable-features=TantalumOpenLinksInLittleWindow",
]);
check(off !== undefined, "with the switch off the link opens", off);
check(
    off && !isLittle(off),
    "with the switch off it opens in a normal window",
    off,
);

server.close();
process.exit(failures ? 1 : 0);
