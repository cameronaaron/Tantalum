// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks that a container tab shows its container: the address bar has a
// chip with the container's name while that tab is active, and the tab
// itself knows its container, in the sidebar and with the tabs across the
// top. A normal tab shows neither. The colours are checked by eye. The
// window comes to the front briefly: the app's launcher drops debugging
// switches, so the check starts the browser itself.
//
//   TANTALUM_WINDOW_TESTS=1 node macos/tests/container_indicator.mjs \
//       ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(`<title>${req.url}</title><p>${req.url}`);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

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
    const call = (method, params = {}) =>
        new Promise((r) => {
            const n = ++next;
            pending.set(n, r);
            ws.send(JSON.stringify({ id: n, method, params }));
        });
    return { call, close: () => ws.close() };
}

// Every view named one of `names` in a fresh UI DevTools tree, with its
// properties.
async function views(uiPort, names) {
    const ui = await connect(`ws://127.0.0.1:${uiPort}/0`);
    try {
        await ui.call("DOM.enable");
        await ui.call("CSS.enable");
        const doc = await ui.call("DOM.getDocument");
        const found = [];
        const walk = (n) => {
            const a = n.attributes ?? [];
            const i = a.indexOf("name");
            if (i >= 0 && names.includes(a[i + 1])) found.push(n);
            (n.children ?? []).forEach(walk);
        };
        walk(doc.result.root);
        const out = [];
        for (const n of found) {
            const styles = await ui.call("CSS.getMatchedStylesForNode", {
                nodeId: n.nodeId,
            });
            const props = {};
            for (const m of styles.result?.matchedCSSRules ?? [])
                for (const p of m.rule.style.cssProperties)
                    props[p.name] = p.value;
            out.push(props);
        }
        return out;
    } finally {
        ui.close();
    }
}

async function runCase(label, preferences) {
    const uiPort = 9300 + Math.floor(Math.random() * 300);
    const cdpPort = 9600 + Math.floor(Math.random() * 300);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-indicator-"));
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
            "--disable-backgrounding-occluded-windows",
            `--user-data-dir=${profile}`,
            `--enable-ui-devtools=${uiPort}`,
            `--remote-debugging-port=${cdpPort}`,
            "--tantalum-container=work",
            `${origin}/work`,
        ],
        { stdio: "ignore" },
    );
    let cdp;
    try {
        let work;
        for (let i = 0; i < 30 && !work; i++) {
            await sleep(1000);
            const list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`)
                .then((r) => r.json())
                .catch(() => []);
            work = list.find((t) => t.url === `${origin}/work`);
        }
        if (!work) throw new Error("the container tab never opened");
        const version = await fetch(
            `http://127.0.0.1:${cdpPort}/json/version`,
        ).then((r) => r.json());
        cdp = await connect(version.webSocketDebuggerUrl);
        const plain = await cdp.call("Target.createTarget", {
            url: `${origin}/plain`,
        });
        await sleep(2000);

        const chip = async () =>
            (await views(uiPort, ["TantalumContainerChip"]))[0];
        const shown = (c) => c?.Visible === "true" && c?.IsDrawn === "true";

        const onPlain = await chip();
        check(
            onPlain !== undefined && !shown(onPlain),
            `${label}: a normal tab has no container chip`,
            onPlain,
        );

        await cdp.call("Target.activateTarget", { targetId: work.id });
        await sleep(1500);
        const onWork = await chip();
        check(
            shown(onWork) && onWork.Text === "Work",
            `${label}: the container tab shows a Work chip`,
            onWork,
        );

        await cdp.call("Target.activateTarget", {
            targetId: plain.result.targetId,
        });
        await sleep(1500);
        check(
            !shown(await chip()),
            `${label}: the chip goes when a normal tab is active again`,
        );

        const tabs = (await views(uiPort, ["Tab", "TabView"])).map(
            (t) => t.TantalumContainer,
        );
        check(
            tabs.filter((c) => c === "Work").length === 1 &&
                tabs.filter((c) => c === "").length === 1,
            `${label}: only the container tab knows its container`,
            tabs,
        );
    } finally {
        await cdp?.call("Browser.close").catch(() => {});
        cdp?.close();
        await sleep(2000);
        browser.kill();
        rmSync(profile, { recursive: true, force: true });
    }
}

try {
    await runCase("sidebar tabs");
    await runCase("tabs across the top", {
        vertical_tabs: { enabled: false },
    });
} catch (e) {
    check(false, "the check ran", String(e));
} finally {
    server.close();
}
process.exit(failures ? 1 : 0);
