// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks the toolbar row at the top of the sidebar. By default it is clean:
// no navigation, profile, menu or extensions buttons, only the address bar.
// With the clean sidebar switched off, back, forward, reload and the menu
// are drawn beside the window controls and nothing is pushed behind the
// overflow chevron. Runs again on a profile
// that saved Chromium's old 240-point default, which every profile from
// builds 1 and 2 has. Reads the live views through Chromium's UI DevTools,
// in a window that opens without taking focus.
//
//   node macos/tests/toolbar_row.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
    const sidebarNodes = {};
    const find = (n, parent) => {
        if (!toolbar && name(n) === "ToolbarView") toolbar = n;
        for (const s of SIDEBAR_NODES)
            if (name(n) === s && !sidebarNodes[s]) sidebarNodes[s] = n;
        if (name(n) === "VerticalTabStripBottomContainer")
            sidebarNodes.BottomParent ??= parent;
        (n.children ?? []).forEach((c) => find(c, n));
    };
    find(doc.result.root);
    const propsOf = async (node) => {
        const styles = await call("CSS.getMatchedStylesForNode", {
            nodeId: node.nodeId,
        });
        const props = {};
        for (const m of styles.result?.matchedCSSRules ?? []) {
            for (const p of m.rule.style.cssProperties)
                props[p.name] ??= p.value;
        }
        return {
            drawn: props.IsDrawn === "true",
            x: Number(props.X),
            y: Number(props.Y),
            height: Number(props.Height),
        };
    };
    const out = [];
    for (const child of toolbar?.children ?? []) {
        out.push({ name: name(child), ...(await propsOf(child)) });
    }
    out.sidebar = {};
    for (const [key, node] of Object.entries(sidebarNodes))
        out.sidebar[key] = await propsOf(node);
    ws.close();
    return out;
}

// Sidebar views the clean case looks at, besides the toolbar's children.
const SIDEBAR_NODES = [
    "TopContainerButton",
    "TabStripComboButton",
    "VerticalTabStripBottomContainer",
    "NewTabButton",
];

async function runCase(label, preferences, flags, clean) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-toolbar-"));
    if (preferences) {
        mkdirSync(join(profile, "Default"));
        writeFileSync(
            join(profile, "Default", "Preferences"),
            JSON.stringify(preferences),
        );
    }
    const browser = spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--use-mock-keychain",
            "--no-first-run",
            // No window at launch; a background reopen makes one without focus.
            "--no-startup-window",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${port}`,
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
            if (children.some((c) => c.name === "LocationBarView" && c.drawn))
                break;
        }
        const drawn = children.filter((c) => c.drawn).map((c) => c.name);
        check(drawn.length > 0, `${label}: the toolbar is on screen`, children);
        if (clean) {
            const hidden = [
                "BackForwardButton",
                "ReloadButton",
                "BrowserAppMenuButton",
                "AvatarToolbarButton",
                "ExtensionsToolbarDesktop",
            ].filter((n) => drawn.includes(n));
            check(
                hidden.length === 0,
                `${label}: no navigation, profile, menu or extensions buttons`,
                drawn,
            );
            check(
                drawn.includes("LocationBarView") &&
                    !drawn.includes("OverflowButton"),
                `${label}: the address bar shows, and nothing overflows`,
                drawn,
            );
            const side = children.sidebar;
            check(
                !side.TopContainerButton?.drawn &&
                    !side.TabStripComboButton?.drawn,
                `${label}: no collapse, tab group or tab search buttons`,
                side,
            );
            const row = side.VerticalTabStripBottomContainer;
            const button = side.NewTabButton;
            check(
                button?.drawn &&
                    row.y + button.y + button.height >=
                        side.BottomParent.height - 24,
                `${label}: the New Tab row is at the foot of the sidebar`,
                side,
            );
            return;
        }
        check(
            drawn.filter((n) => n === "BackForwardButton").length === 2,
            `${label}: back and forward are both drawn`,
            drawn,
        );
        check(
            drawn.includes("BrowserAppMenuButton"),
            `${label}: the menu button is drawn`,
            drawn,
        );
        check(
            !drawn.includes("OverflowButton"),
            `${label}: nothing is in the overflow chevron`,
            drawn,
        );
        const location = children.find((c) => c.name === "LocationBarView");
        const buttons = children.filter(
            (c) => c.drawn && c.name !== "LocationBarView",
        );
        check(
            location?.drawn && buttons.every((b) => b.x > 60),
            `${label}: the buttons start past the window controls`,
            buttons,
        );
    } finally {
        browser.kill();
        await sleep(1000);
        rmSync(profile, { recursive: true, force: true });
    }
}

await runCase("clean sidebar (default)", undefined, [], true);
const allButtons = ["--disable-features=TantalumCleanSidebar"];
await runCase("all buttons, fresh profile", undefined, allButtons, false);
await runCase(
    "all buttons, saved 240 width",
    { vertical_tabs: { uncollapsed_width: 240 } },
    allButtons,
    false,
);
process.exit(failures ? 1 : 0);
