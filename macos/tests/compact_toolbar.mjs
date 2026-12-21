// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks the compact toolbar switch: with it on the address bar and the
// reload button are 28 points tall, and with it off they keep Chromium's 34.
// Reads the live views through Chromium's UI DevTools, in a window that
// opens without taking focus.
//
//   node macos/tests/compact_toolbar.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const id = execFileSync(
    "/usr/libexec/PlistBuddy",
    ["-c", "Print :CFBundleIdentifier", join(app, "Contents/Info.plist")],
    { encoding: "utf8" },
).trim();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let failures = 0;
const check = (ok, what, detail) => {
    console.log(
        `${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`,
    );
    if (!ok) failures++;
};

// The toolbar's direct children, with each one's view properties.
async function toolbarChildren(port) {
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
    let toolbar;
    const find = (n) => {
        if (!toolbar && name(n) === "ToolbarView") toolbar = n;
        (n.children ?? []).forEach(find);
    };
    find(doc.result.root);
    const out = [];
    for (const child of toolbar?.children ?? []) {
        const styles = await call("CSS.getMatchedStylesForNode", {
            nodeId: child.nodeId,
        });
        const props = {};
        for (const m of styles.result?.matchedCSSRules ?? []) {
            for (const p of m.rule.style.cssProperties)
                props[p.name] ??= p.value;
        }
        out.push({
            name: name(child),
            drawn: props.IsDrawn === "true",
            x: Number(props.X),
            height: Number(props.Height),
        });
    }
    ws.close();
    return out;
}

async function heights(flags) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-compact-"));
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--use-mock-keychain",
            "--no-first-run",
            "--no-startup-window",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${port}`,
            // Measured on the full button row; toolbar_row.mjs checks the
            // clean sidebar.
            "--disable-features=TantalumCleanSidebar",
            ...flags,
        ],
        { stdio: "ignore" },
    );
    try {
        await sleep(8000);
        execFileSync("open", ["-g", "-b", id]);
        let children = [];
        for (let i = 0; i < 20; i++) {
            await sleep(1000);
            children = await toolbarChildren(port).catch(() => []);
            if (children.some((c) => c.name === "ReloadButton" && c.drawn))
                break;
        }
        const of = (n) => children.find((c) => c.name === n)?.height;
        return { location: of("LocationBarView"), reload: of("ReloadButton") };
    } finally {
        browser.kill();
        await sleep(1500);
        rmSync(profile, { recursive: true, force: true });
    }
}

const normal = await heights([]);
check(normal.location === 34, "by default the address bar is 34 tall", normal);
check(normal.reload === 34, "by default the reload button is 34 tall", normal);
const compact = await heights(["--enable-features=TantalumCompactToolbar"]);
check(compact.location === 28, "compact: the address bar is 28 tall", compact);
check(compact.reload === 28, "compact: the reload button is 28 tall", compact);
process.exit(failures ? 1 : 0);
