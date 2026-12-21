// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks that elements hidden with Hide Element stay hidden on their site.
// Seeds a profile with saved selectors for 127.0.0.1, loads pages there and
// on localhost, and reads what the page shows.
//
//   node macos/tests/hidden_elements.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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

// The ad insists on being shown, the way pages fight content blockers.
const server = createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end(
        `<title>${req.url}</title>` +
            `<style>#ad{display:block!important}</style>` +
            `<div id="ad">ad</div><p>keep</p>` +
            `<div><span id="a">a</span><span id="b">b</span></div>`,
    );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { port: webPort } = server.address();
const origin = `http://127.0.0.1:${webPort}`;
const other = `http://localhost:${webPort}`;

const port = 9300 + Math.floor(Math.random() * 600);
const profile = mkdtempSync(join(tmpdir(), "tantalum-hidden-elements-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
mkdirSync(join(profile, "Default"));
writeFileSync(
    join(profile, "Default", "Preferences"),
    JSON.stringify({
        session: { restore_on_startup: 5 },
        tantalum: {
            hidden_elements: {
                "127.0.0.1": [
                    "#ad",
                    "body > div:nth-of-type(2) > span:nth-of-type(2)",
                    // Never used: they could reach past the saved element.
                    "body{display:none}",
                    "*",
                ],
            },
        },
    }),
);

const browser = spawn(
    join(app, "Contents/MacOS/Tantalum Browser"),
    [
        "--headless=new",
        // Keep the login keychain out of it: with HOME elsewhere, macOS
        // can't find it and offers to reset the user's keychain.
        "--use-mock-keychain",
        `--user-data-dir=${profile}`,
        `--remote-debugging-port=${port}`,
        "about:blank",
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
    const evaluate = async (sessionId, expression) =>
        (
            await send(
                "Runtime.evaluate",
                { expression, returnByValue: true, awaitPromise: true },
                sessionId,
            )
        ).result?.result?.value;
    const open = async (url) => {
        const t = await send("Target.createTarget", { url });
        await sleep(2000);
        return (
            await send("Target.attachToTarget", {
                targetId: t.result.targetId,
                flatten: true,
            })
        ).result.sessionId;
    };
    const shown = (s, selector) =>
        evaluate(
            s,
            `getComputedStyle(document.querySelector(${JSON.stringify(selector)})).display !== "none"`,
        );

    const page = await open(`${origin}/first`);
    check(!(await shown(page, "#ad")), "a saved element is hidden");
    check(!(await shown(page, "#b")), "an element saved by its path is hidden");
    check(await shown(page, "#a"), "its sibling stays");
    check(await shown(page, "p"), "the rest of the page stays");
    check(
        await shown(page, "body"),
        "a selector that could reach past an element is never used",
    );

    await evaluate(
        page,
        `(() => { document.getElementById("ad").remove();
            const d = document.createElement("div"); d.id = "ad";
            document.body.append(d); })()`,
    );
    check(
        !(await shown(page, "#ad")),
        "an element the page adds back is hidden too",
    );

    await send("Page.navigate", { url: `${origin}/second` }, page);
    await sleep(2000);
    check(
        !(await shown(page, "#ad")),
        "it stays hidden on the site's next page",
    );

    const elsewhere = await open(`${other}/first`);
    check(await shown(elsewhere, "#ad"), "another site is left alone");

    await send("Browser.close");
} catch (e) {
    check(false, "the check ran", String(e));
    browser.kill();
}
await new Promise((r) =>
    browser.exitCode === null ? browser.once("exit", r) : r(),
);
server.close();
rmSync(profile, { recursive: true, force: true });
rmSync(home, { recursive: true, force: true });
console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
