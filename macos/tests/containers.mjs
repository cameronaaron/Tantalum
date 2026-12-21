// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks container tabs: launches Tantalum headless with
// --tantalum-container=work on a page that sets a cookie and localStorage.
// A normal tab must not see them; a link opened in a new tab, a Command-click,
// and pop-ups with and without an opener must stay in the container.
//
//   node macos/tests/containers.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import {
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    rmSync,
    writeFileSync,
} from "node:fs";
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

// /set sets a cookie and localStorage; every page has a link to /read that
// fills its top-left corner.
const server = createServer((req, res) => {
    const headers = { "content-type": "text/html" };
    if (req.url.startsWith("/set"))
        headers["set-cookie"] = "jar=work; Path=/; Max-Age=3600";
    res.writeHead(200, headers);
    res.end(
        `<title>${req.url}</title>` +
            "<a target=_blank href=/read style='display:block;height:200px'>read</a>" +
            (req.url.startsWith("/set")
                ? "<script>localStorage.jar='work'</script>"
                : ""),
    );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const origin = `http://127.0.0.1:${server.address().port}`;

const port = 9300 + Math.floor(Math.random() * 600);
const profile = mkdtempSync(join(tmpdir(), "tantalum-containers-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
// Tantalum blocks every pop-up until a site is allowed; allow them here.
mkdirSync(join(profile, "Default"));
writeFileSync(
    join(profile, "Default", "Preferences"),
    JSON.stringify({
        profile: { default_content_setting_values: { popups: 1 } },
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
        "--tantalum-container=work",
        `${origin}/set`,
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
    const pages = async () =>
        (await send("Target.getTargets")).result.targetInfos.filter(
            (t) => t.type === "page",
        );
    const attach = async (targetId) =>
        (await send("Target.attachToTarget", { targetId, flatten: true }))
            .result.sessionId;
    const evaluate = async (sessionId, expression) =>
        (
            await send(
                "Runtime.evaluate",
                { expression, returnByValue: true, userGesture: true },
                sessionId,
            )
        ).result?.result?.value;
    const jar = (sessionId) =>
        evaluate(
            sessionId,
            "JSON.stringify([document.cookie, localStorage.jar ?? ''])",
        );
    const inContainer = JSON.stringify(["jar=work", "work"]);
    const outside = JSON.stringify(["", ""]);

    let start;
    for (let i = 0; i < 20 && !start; i++) {
        await sleep(500);
        start = (await pages()).find((p) => p.url.startsWith(`${origin}/set`));
    }
    if (!start) throw new Error("the launch page never opened");
    const work = await attach(start.targetId);
    await sleep(1000);
    check(
        (await jar(work)) === inContainer,
        "the launch page set its cookie and storage",
        await jar(work),
    );

    const plain = await send("Target.createTarget", { url: `${origin}/read` });
    await sleep(1500);
    const plainSession = await attach(plain.result.targetId);
    check(
        (await jar(plainSession)) === outside,
        "a normal tab doesn't see the container's cookie or storage",
        await jar(plainSession),
    );

    // Runs `action` in the container tab and reads the jar of the new tab.
    const opened = async (what, action) => {
        const before = new Set((await pages()).map((p) => p.targetId));
        await action();
        await sleep(2000);
        const fresh = (await pages()).filter((p) => !before.has(p.targetId));
        if (fresh.length !== 1) {
            check(false, `${what} opens one tab`, fresh.length);
            return;
        }
        const s = await attach(fresh[0].targetId);
        await sleep(500);
        const got = await jar(s);
        check(got === inContainer, `${what} stays in the container`, got);
        await send("Target.closeTarget", { targetId: fresh[0].targetId });
    };
    await opened("a target=_blank link", () =>
        evaluate(work, "document.querySelector('a').click()"),
    );
    await opened("window.open with noopener", () =>
        evaluate(work, "window.open('/read', '_blank', 'noopener'), 1"),
    );
    await opened("window.open with an opener", () =>
        evaluate(work, "window.open('/read', '_blank'), 1"),
    );
    await opened("a Command-click", async () => {
        for (const type of ["mousePressed", "mouseReleased"])
            await send(
                "Input.dispatchMouseEvent",
                {
                    type,
                    x: 40,
                    y: 40,
                    button: "left",
                    buttons: type === "mousePressed" ? 1 : 0,
                    clickCount: 1,
                    modifiers: 4,
                },
                work,
            );
    });

    const ext = join(profile, "Default", "Storage", "ext");
    check(
        existsSync(ext) && readdirSync(ext).includes("tantalum-container"),
        "the container keeps its data in its own folder",
        existsSync(ext) ? readdirSync(ext) : "no Storage/ext",
    );
} finally {
    browser.kill();
    server.close();
    await sleep(1000);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
