// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks the script behind Edit > Find > Find and Replace. It reads the
// script from its patch and runs it the way the browser does, in an isolated
// world of a test page, then reads the page's fields back.
//
//   node macos/tests/find_replace.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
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

// The script exactly as the patch adds it.
const patches = join(
    dirname(fileURLToPath(import.meta.url)),
    "../../patches/macos/trivalent",
);
const patch = readdirSync(patches)
    .filter((f) => f.endsWith(".patch"))
    .map((f) => readFileSync(join(patches, f), "utf8"))
    .find((t) => t.includes("kTantalumFindReplaceScript[] = R\"JS("));
if (!patch) throw new Error("no patch adds kTantalumFindReplaceScript");
const added = patch.split("\n").filter((l) => l.startsWith("+")).map((l) => l.slice(1));
const start = added.findIndex((l) => l.includes('kTantalumFindReplaceScript[] = R"JS('));
const end = added.findIndex((l, i) => i > start && l.startsWith(')JS";'));
const script = added.slice(start + 1, end).join("\n");

const page =
    "data:text/html," +
    encodeURIComponent(
        `<input id=t value="a cat and a cat"><input id=r readonly value="cat">` +
            `<input id=p type=password value="cat"><input id=n type=number value=7>` +
            `<textarea id=x>cat</textarea><div id=e contenteditable>my cat</div>` +
            `<script>window.events = []; document.addEventListener("input",` +
            ` (e) => events.push(e.target.id), true);</script>`,
    );

const port = 9300 + Math.floor(Math.random() * 600);
const profile = mkdtempSync(join(tmpdir(), "tantalum-find-replace-"));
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
    if (!version) throw new Error("the browser never opened its debugging port");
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

    const { result: { targetId } } = await send("Target.createTarget", { url: "about:blank" });
    const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
    const evaluate = async (expression, contextId) =>
        (
            await send(
                "Runtime.evaluate",
                { expression, returnByValue: true, ...(contextId ? { contextId } : {}) },
                sessionId,
            )
        ).result?.result?.value;

    // A fresh page, then the script run in an isolated world as the browser
    // runs it; returns what it counted and what the page then shows.
    const run = async (focus, find, replacement) => {
        await send("Page.navigate", { url: page }, sessionId);
        await sleep(800);
        if (focus) await evaluate(`document.getElementById(${JSON.stringify(focus)}).focus()`);
        const tree = await send("Page.getFrameTree", {}, sessionId);
        const world = await send(
            "Page.createIsolatedWorld",
            { frameId: tree.result.frameTree.frame.id, worldName: "tantalum-test" },
            sessionId,
        );
        const count = await evaluate(
            `${script}(${JSON.stringify(find)}, ${JSON.stringify(replacement)})`,
            world.result.executionContextId,
        );
        const state = await evaluate(`({
            t: t.value, r: r.value, p: p.value, n: n.value, x: x.value,
            e: e.textContent, events: [...new Set(events)].sort(),
        })`);
        return { count, ...state };
    };

    let s = await run(null, "cat", "dog");
    check(s.count === 3, "with no field focused every text field is searched", s);
    check(s.t === "a dog and a dog" && s.x === "dog", "matches in text fields are replaced", s);
    check(s.r === "cat" && s.p === "cat" && s.e === "my cat", "read-only, password and unfocused editable text stay", s);
    check(JSON.stringify(s.events) === '["t","x"]', "each changed field gets an input event", s);

    s = await run("x", "cat", "$&!");
    check(s.x === "$&!" && s.t === "a cat and a cat", "a focused field is the only one changed", s);
    check(s.count === 1, "the count covers only the focused field", s);

    s = await run("e", "cat", "bird");
    check(s.e === "my bird" && s.t === "a cat and a cat", "a focused editable area is changed on its own", s);

    s = await run(null, "", "x");
    check(s.count === 0 && s.t === "a cat and a cat", "an empty search changes nothing", s);

    s = await run("x", "cat", '"); document.title = ("x');
    check(s.x === '"); document.title = ("x', "quotes in the replacement are taken literally", s);

    ws.close();
} finally {
    browser.kill();
    await sleep(500);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
