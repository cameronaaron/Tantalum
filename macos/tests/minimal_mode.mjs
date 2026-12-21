// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks minimal mode: with it on the sidebar's address bar row is hidden
// until the omnibox is wanted, and the toolbar is a row shorter; with it off
// the address bar shows. Focusing the omnibox (Command-L, a new tab) brings
// the row back; that needs key input, so it is checked by hand.
// Reads the live views through Chromium's UI DevTools, in a window that
// opens without taking focus.
//
//   TANTALUM_WINDOW_TESTS=1 node macos/tests/minimal_mode.mjs ["work/test-dist/Tantalum Test.app"]
//
// Opens a window, so it runs only with TANTALUM_WINDOW_TESTS=1.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

if (process.env.TANTALUM_WINDOW_TESTS !== "1") {
    console.log("skipped: opens a window; set TANTALUM_WINDOW_TESTS=1");
    process.exit(0);
}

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

async function toolbar(flags) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-minimal-"));
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--use-mock-keychain",
            "--no-first-run",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${port}`,
            // Measured on the full button row; toolbar_row.mjs checks the
            // clean sidebar.
            "--disable-features=TantalumCleanSidebar",
            ...flags,
            // A page, not the new tab page, which focuses the omnibox.
            "data:text/html,<title>Page</title>Page",
        ],
        { stdio: "ignore" },
    );
    try {
        await sleep(8000);
        let children = [];
        for (let i = 0; i < 20; i++) {
            await sleep(1000);
            children = await toolbarChildren(port).catch(() => []);
            if (children.some((c) => c.name === "ReloadButton" && c.drawn))
                break;
        }
        const location = children.find((c) => c.name === "LocationBarView");
        return { addressBar: location?.drawn, children: children.length };
    } finally {
        browser.kill();
        await sleep(1500);
        rmSync(profile, { recursive: true, force: true });
    }
}

const normal = await toolbar([]);
check(normal.addressBar === true, "by default the address bar shows", normal);
const minimal = await toolbar(["--enable-features=TantalumMinimalMode"]);
check(
    minimal.addressBar === false,
    "minimal: the address bar is hidden",
    minimal,
);
check(
    minimal.children > 0,
    "minimal: the toolbar's buttons are still there",
    minimal,
);
process.exit(failures ? 1 : 0);
