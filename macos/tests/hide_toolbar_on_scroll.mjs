// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks that the toolbar tucks away while a page scrolls down and comes back
// on a scroll up, a new tab or a new page, and that it doesn't flicker near
// the bottom of a page. It only applies with the tabs across the top; the
// sidebar layouts and the switch turned off keep it. Command-L and focus in
// the address bar can't be driven in a background window, so they are
// checked by hand.
//
//   TANTALUM_WINDOW_TESTS=1 node macos/tests/hide_toolbar_on_scroll.mjs \
//       ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

if (process.env.TANTALUM_WINDOW_TESTS !== "1") {
    console.log("skipped: opens a window; set TANTALUM_WINDOW_TESTS=1");
    process.exit(0);
}

const app = testApp(process.argv[2]);
const bundleId = execFileSync(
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

// Each hide or show resizes the page, so the page counts its resizes.
const tall =
    "data:text/html,<title>Tall</title><body style='height:20000px'>Tall" +
    "<script>resizes=0;addEventListener('resize',()=>resizes++)</script>";

// A JSON-RPC connection over a WebSocket.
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
    const call = (method, params = {}, sessionId) =>
        new Promise((r) => {
            const n = ++next;
            pending.set(n, r);
            ws.send(JSON.stringify({ id: n, method, params, sessionId }));
        });
    return { call, close: () => ws.close() };
}

// The first view named `name` in a fresh UI DevTools tree.
async function findView(ui, name) {
    await ui.call("DOM.enable");
    await ui.call("CSS.enable");
    const doc = await ui.call("DOM.getDocument");
    let found;
    const find = (n) => {
        const a = n.attributes ?? [];
        const i = a.indexOf("name");
        if (!found && i >= 0 && a[i + 1] === name) found = n;
        (n.children ?? []).forEach(find);
    };
    find(doc.result.root);
    return found;
}

// Whether the ToolbarView is drawn, read fresh from UI DevTools.
async function toolbarDrawn(uiPort) {
    const ui = await connect(`ws://127.0.0.1:${uiPort}/0`);
    try {
        const toolbar = await findView(ui, "ToolbarView");
        if (!toolbar) return undefined;
        const styles = await ui.call("CSS.getMatchedStylesForNode", {
            nodeId: toolbar.nodeId,
        });
        for (const m of styles.result?.matchedCSSRules ?? []) {
            for (const p of m.rule.style.cssProperties)
                if (p.name === "IsDrawn") return p.value === "true";
        }
        return undefined;
    } finally {
        ui.close();
    }
}

// Polls until the toolbar's drawn state is `want`, or gives up.
async function waitDrawn(uiPort, want) {
    let drawn;
    for (let i = 0; i < 10; i++) {
        drawn = await toolbarDrawn(uiPort).catch(() => undefined);
        if (drawn === want) break;
        await sleep(300);
    }
    return drawn;
}

async function runCase(label, preferences, flags, expectHiding) {
    const uiPort = 9300 + Math.floor(Math.random() * 300);
    const cdpPort = 9600 + Math.floor(Math.random() * 300);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-hide-toolbar-"));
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
            // Keep drawing while other windows cover this one.
            "--disable-backgrounding-occluded-windows",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${uiPort}`,
            `--remote-debugging-port=${cdpPort}`,
            ...flags,
        ],
        { stdio: "ignore" },
    );
    try {
        await sleep(8000);
        execFileSync("open", ["-g", "-b", bundleId]);
        let page;
        for (let i = 0; i < 20 && !page; i++) {
            await sleep(1000);
            const list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`)
                .then((r) => r.json())
                .catch(() => []);
            page = list.find((t) => t.type === "page");
        }
        if (!page) throw new Error("no page target");
        const version = await fetch(
            `http://127.0.0.1:${cdpPort}/json/version`,
        ).then((r) => r.json());
        const cdp = await connect(version.webSocketDebuggerUrl);
        const {
            result: { sessionId },
        } = await cdp.call("Target.attachToTarget", {
            targetId: page.id,
            flatten: true,
        });
        await cdp.call("Page.navigate", { url: tall }, sessionId);
        await sleep(1500);
        const scrollY = async () =>
            (
                await cdp.call(
                    "Runtime.evaluate",
                    { expression: "scrollY", returnByValue: true },
                    sessionId,
                )
            ).result?.result?.value;
        const evaluate = async (expression) =>
            (
                await cdp.call(
                    "Runtime.evaluate",
                    { expression, returnByValue: true },
                    sessionId,
                )
            ).result?.result?.value;
        const wheel = async (deltaY) => {
            for (let i = 0; i < 4; i++) {
                await cdp.call(
                    "Input.dispatchMouseEvent",
                    { type: "mouseWheel", x: 300, y: 300, deltaX: 0, deltaY },
                    sessionId,
                );
                await sleep(100);
            }
            await sleep(500);
        };

        check(
            (await waitDrawn(uiPort, true)) === true,
            `${label}: the toolbar shows before scrolling`,
        );
        const before = await scrollY();
        await wheel(300);
        const after = await scrollY();
        check(after > before, `${label}: the page scrolled down`, {
            before,
            after,
        });
        const down = await waitDrawn(uiPort, !expectHiding);
        check(
            down === !expectHiding,
            expectHiding
                ? `${label}: scrolling down hides the toolbar`
                : `${label}: scrolling down keeps the toolbar`,
            { drawn: down },
        );
        if (!expectHiding) return;

        await wheel(-200);
        check(
            (await waitDrawn(uiPort, true)) === true,
            `${label}: scrolling up brings the toolbar back`,
        );

        await wheel(300);
        check(
            (await waitDrawn(uiPort, false)) === false,
            `${label}: scrolling down again hides it again`,
        );
        await cdp.call("Page.navigate", { url: `${tall}<p>next` }, sessionId);
        check(
            (await waitDrawn(uiPort, true)) === true,
            `${label}: a new page brings the toolbar back`,
        );

        // Scrolling to the bottom resizes the page once, for the hide.
        await wheel(-200);
        await waitDrawn(uiPort, true);
        await evaluate("resizes = 0");
        await wheel(300);
        await evaluate("scrollTo({top: document.body.scrollHeight})");
        await sleep(800);
        const toBottom = await evaluate("resizes");
        check(
            toBottom === 1,
            `${label}: scrolling to the bottom resizes the page once`,
            { resizes: toBottom },
        );

        // A page just taller than the window: hiding the toolbar leaves
        // nothing to scroll, so the position bounces back up. The toolbar
        // must come back and stay, not flicker on every scroll down.
        await cdp.call("Page.navigate", { url: tall }, sessionId);
        await waitDrawn(uiPort, true);
        await sleep(1000);
        await evaluate(
            "document.body.style.height = innerHeight + 20 + 'px'; resizes = 0",
        );
        await sleep(300);
        await wheel(100);
        await wheel(100);
        const bounces = await evaluate("resizes");
        check(
            (await waitDrawn(uiPort, true)) === true && bounces <= 2,
            `${label}: a page just taller than the window settles shown`,
            { resizes: bounces },
        );

        await cdp.call("Page.navigate", { url: tall }, sessionId);
        await waitDrawn(uiPort, true);
        await sleep(1000);
        await wheel(300);
        check(
            (await waitDrawn(uiPort, false)) === false,
            `${label}: hidden before opening a tab`,
        );
        const {
            result: { targetId: blank },
        } = await cdp.call("Target.createTarget", { url: "about:blank" });
        check(
            (await waitDrawn(uiPort, true)) === true,
            `${label}: switching to a new tab brings the toolbar back`,
        );
        await cdp.call("Target.closeTarget", { targetId: blank });
        await sleep(1000);

        cdp.close();
    } finally {
        browser.kill();
        await sleep(1000);
        rmSync(profile, { recursive: true, force: true });
    }
}

const topTabs = { vertical_tabs: { enabled: false } };
await runCase("tabs across the top", topTabs, [], true);
await runCase(
    "switch off",
    topTabs,
    ["--disable-features=TantalumHideToolbarOnScroll"],
    false,
);
await runCase("sidebar tabs", undefined, [], false);
await runCase(
    "collapsed sidebar",
    { vertical_tabs: { collapsed_state: true } },
    [],
    false,
);
process.exit(failures ? 1 : 0);
