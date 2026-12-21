// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks the quiet address bar: on a page that isn't bookmarked, the address
// bar shows neither the bookmark star nor the JavaScript JIT icon, and with
// the switch off it shows both. A bookmarked page's star is checked by hand.
// Reads the live views through Chromium's UI DevTools.
//
//   TANTALUM_WINDOW_TESTS=1 node macos/tests/quiet_address_bar.mjs ["work/test-dist/Tantalum Test.app"]
//
// Opens a window, so it runs only with TANTALUM_WINDOW_TESTS=1.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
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

// The tooltips of the page action icons the address bar draws.
async function pageActions(port) {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/0`);
    await new Promise((resolve, reject) => {
        ws.onopen = resolve;
        ws.onerror = () => reject(new Error("no UI DevTools"));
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
    const name = (n) => {
        const a = n.attributes ?? [];
        const i = a.indexOf("name");
        return i >= 0 ? a[i + 1] : n.nodeName;
    };
    await call("DOM.enable");
    await call("CSS.enable");
    const doc = await call("DOM.getDocument");
    const views = [];
    const find = (n) => {
        if (name(n) === "PageActionView") views.push(n);
        (n.children ?? []).forEach(find);
    };
    find(doc.result.root);
    const out = [];
    for (const view of views) {
        const styles = await call("CSS.getMatchedStylesForNode", {
            nodeId: view.nodeId,
        });
        const props = {};
        for (const m of styles.result?.matchedCSSRules ?? []) {
            for (const p of m.rule.style.cssProperties)
                props[p.name] ??= p.value;
        }
        if (props.IsDrawn === "true") out.push(props.Tooltip ?? "");
    }
    ws.close();
    return { found: views.length > 0, drawn: out };
}

const server = createServer((_, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end("<title>Page</title><p>Page</p>");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}/`;

async function icons(flags) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-quiet-"));
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--use-mock-keychain",
            "--no-first-run",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${port}`,
            ...flags,
            url,
        ],
        { stdio: "ignore" },
    );
    try {
        await sleep(8000);
        let result = { found: false, drawn: [] };
        for (let i = 0; i < 15; i++) {
            await sleep(1000);
            result = await pageActions(port).catch(() => result);
            if (result.found) break;
        }
        await sleep(1500);
        return await pageActions(port).catch(() => result);
    } finally {
        browser.kill();
        await sleep(1500);
        rmSync(profile, { recursive: true, force: true });
    }
}

const has = (r, text) => r.drawn.some((t) => t.includes(text));
const quiet = await icons([]);
check(
    !has(quiet, "Bookmark"),
    "by default no star on a page that isn't bookmarked",
    quiet,
);
check(!has(quiet, "JIT"), "by default no JavaScript JIT icon", quiet);
const loud = await icons(["--disable-features=TantalumQuietAddressBar"]);
check(has(loud, "Bookmark"), "switched off, the star shows", loud);
check(has(loud, "JIT"), "switched off, the JavaScript JIT icon shows", loud);
server.close();
process.exit(failures ? 1 : 0);
