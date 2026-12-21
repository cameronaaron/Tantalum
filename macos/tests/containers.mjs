// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Checks container tabs: launches Tantalum headless with
// --tantalum-container=work on a page that sets a cookie and localStorage.
// A normal tab must not see them; a link opened in a new tab, a Command-click,
// and pop-ups with and without an opener must stay in the container, and so
// must the tab after it sleeps and after a relaunch.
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
    readFileSync,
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
// chrome://discards, which puts a tab to sleep here, is a debugging page.
writeFileSync(
    join(profile, "Local State"),
    JSON.stringify({ internal_only_uis_enabled: true }),
);
const launch = (extra) =>
    spawn(
        join(app, "Contents/MacOS/Tantalum Browser"),
        [
            "--headless=new",
            // Keep the login keychain out of it: with HOME elsewhere, macOS
            // can't find it and offers to reset the user's keychain.
            "--use-mock-keychain",
            `--user-data-dir=${profile}`,
            `--remote-debugging-port=${port}`,
            ...extra,
        ],
        { stdio: "ignore", env: { ...process.env, HOME: home } },
    );
let browser = launch(["--tantalum-container=work", `${origin}/set`]);

// Connects to the browser's DevTools endpoint and returns small helpers.
async function connect() {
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
                {
                    expression,
                    returnByValue: true,
                    awaitPromise: true,
                    userGesture: true,
                },
                sessionId,
            )
        ).result?.result?.value;
    const jar = (sessionId) =>
        evaluate(
            sessionId,
            "JSON.stringify([document.cookie, localStorage.jar ?? ''])",
        );
    const load = async (sessionId, url) => {
        await send("Page.navigate", { url }, sessionId);
        await sleep(1500);
    };
    return { send, pages, attach, evaluate, jar, load };
}
const inContainer = JSON.stringify(["jar=work", "work"]);
const outside = JSON.stringify(["", ""]);

try {
    let { send, pages, attach, evaluate, jar, load } = await connect();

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

    // File > New Container Tab opens a new tab page in the container; an
    // address typed there must stay in it. Headless takes one launch URL, so
    // the container tab goes to its new tab page and back.
    await load(work, "chrome://newtab");
    await load(work, `${origin}/read?typed-on-new-tab`);
    const typed = await jar(work);
    check(
        typed === inContainer,
        "an address typed on a container's new tab page stays in it",
        typed,
    );
    await load(work, `${origin}/set`);

    const plain = await send("Target.createTarget", {
        url: `${origin}/read?plain`,
    });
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
    await opened("an Option-Shift-click into split view", async () => {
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
                    modifiers: 9,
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

    // Sleep: the tab's page is thrown away and its contents replaced. A page
    // that sets nothing then shows which jar the woken tab uses.
    await load(work, `${origin}/read?work`);
    // A tab with DevTools attached can't sleep.
    await send("Target.detachFromTarget", { sessionId: work });
    const discards = await send("Target.createTarget", {
        url: "chrome://discards",
    });
    await sleep(1500);
    const discardsSession = await attach(discards.result.targetId);
    const slept = await evaluate(
        discardsSession,
        `(async () => {
            const m = await import("chrome://discards/discards.js");
            const p = m.getOrCreateDetailsProvider();
            const { infos } = await p.getTabDiscardsInfo();
            const tab = infos.find((i) => i.tabUrl.endsWith("/read?work"));
            if (!tab) return "no tab";
            await p.discardById(tab.id, 0);
            return "asked";
        })()`,
    );
    check(
        slept === "asked",
        "chrome://discards found the container tab",
        slept,
    );
    await sleep(1000);
    const asleep = (await pages()).find((p) => p.url.endsWith("/read?work"));
    if (asleep) {
        const s = await attach(asleep.targetId);
        await send("Page.reload", {}, s);
        await sleep(1500);
        check(
            (await evaluate(s, "document.wasDiscarded")) === true,
            "the container tab slept",
        );
        let got = await jar(s);
        check(
            got === inContainer,
            "a container tab wakes in its container",
            got,
        );
        // A new address, as if typed, doesn't follow the history entry.
        await load(s, `${origin}/read?typed`);
        got = await jar(s);
        check(
            got === inContainer,
            "a woken container tab keeps its container for a new address",
            got,
        );
    } else check(false, "the sleeping tab is still there");

    // Relaunch without the switch: restored tabs keep their containers.
    await sleep(3000);
    await send("Browser.close");
    await new Promise((r) => browser.once("exit", r));
    // An extension's chrome.sessions.restore() reopens a closed tab the way
    // Shift-Command-T does; DevTools has no command for it.
    const extension = join(profile, "..", `${profile.split("/").pop()}-ext`);
    mkdirSync(extension);
    writeFileSync(
        join(extension, "manifest.json"),
        JSON.stringify({
            manifest_version: 3,
            name: "reopen",
            version: "1",
            permissions: ["sessions", "tabs"],
            background: { service_worker: "sw.js" },
        }),
    );
    writeFileSync(join(extension, "sw.js"), "");
    // Tantalum turns extensions off by default.
    const prefsFile = join(profile, "Default", "Preferences");
    const prefs = JSON.parse(readFileSync(prefsFile, "utf8"));
    prefs.extensions = { ...prefs.extensions, disabled: false };
    writeFileSync(prefsFile, JSON.stringify(prefs));
    // Relaunch once without opening anything: restored tabs stay unloaded
    // until shown, and the session is saved again from them.
    browser = launch([]);
    ({ send, pages, attach, evaluate, jar, load } = await connect());
    await sleep(4000);
    await send("Browser.close");
    await new Promise((r) => browser.once("exit", r));
    browser = launch([`--load-extension=${extension}`]);
    ({ send, pages, attach, evaluate, jar, load } = await connect());
    const restored = async (suffix) => {
        let page;
        for (let i = 0; i < 20 && !page; i++) {
            await sleep(500);
            page = (await pages()).find((p) => p.url.endsWith(suffix));
        }
        if (!page) return "not restored";
        const s = await attach(page.targetId);
        await load(s, `${origin}${suffix}`);
        return jar(s);
    };
    const back = await restored("/read?typed");
    check(
        back === inContainer,
        "two relaunches restore the tab to its container",
        back,
    );
    const plainBack = await restored("/read?plain");
    check(
        plainBack === outside,
        "two relaunches leave the normal tab outside",
        plainBack,
    );

    // Close the container tab and reopen it.
    const open = (await pages()).find((p) => p.url.endsWith("/read?typed"));
    await send("Target.closeTarget", { targetId: open.targetId });
    await sleep(1000);
    let worker;
    for (let i = 0; i < 20 && !worker; i++) {
        worker = (await send("Target.getTargets")).result.targetInfos.find(
            (t) =>
                t.type === "service_worker" &&
                t.url.startsWith("chrome-extension://"),
        );
        if (!worker) await sleep(500);
    }
    if (worker) {
        const w = await attach(worker.targetId);
        const reopened = await evaluate(
            w,
            "chrome.sessions.restore().then((s) => s.tab?.url ?? 'no tab')",
        );
        check(
            String(reopened).endsWith("/read?typed"),
            "a closed container tab reopens",
            reopened,
        );
        const again = (await pages()).find((p) =>
            p.url.endsWith("/read?typed"),
        );
        let got = "not reopened";
        if (again) {
            const s = await attach(again.targetId);
            await load(s, `${origin}/read?reopened`);
            got = await jar(s);
        }
        check(
            got === inContainer,
            "a reopened tab goes back to its container",
            got,
        );
    } else check(false, "the test extension loaded");

    // Clear Browsing Data, as the Settings dialog runs it, reaches containers.
    const settings = await send("Target.createTarget", {
        url: "chrome://settings/clearBrowserData",
    });
    await sleep(2000);
    const settingsSession = await attach(settings.result.targetId);
    const cleared = await evaluate(
        settingsSession,
        `(async () => {
            const { sendWithPromise } = await import(
                "chrome://resources/js/cr.js");
            await sendWithPromise("initializeClearBrowsingData");
            await sendWithPromise(
                "clearBrowsingData", ["browser.clear_data.cookies"], 4);
            return "cleared";
        })()`,
    );
    check(cleared === "cleared", "Clear Browsing Data ran", cleared);
    const containerTab = (await pages()).find((p) =>
        p.url.endsWith("/read?reopened"),
    );
    let afterClear = "no container tab";
    if (containerTab) {
        const s = await attach(containerTab.targetId);
        await load(s, `${origin}/read?cleared`);
        afterClear = await jar(s);
        await send("Target.closeTarget", { targetId: containerTab.targetId });
    }
    check(
        afterClear === outside,
        "Clear Browsing Data clears the container",
        afterClear,
    );

    // A storage clean-up, which runs after an extension or web app is
    // removed, keeps containers. The decoy shows it ran.
    await sleep(3000);
    await send("Browser.close");
    await new Promise((r) => browser.once("exit", r));
    const gcPrefs = JSON.parse(readFileSync(prefsFile, "utf8"));
    gcPrefs.storage_partitions = { should_garbage_collect: true };
    writeFileSync(prefsFile, JSON.stringify(gcPrefs));
    mkdirSync(join(ext, "decoy"));
    browser = launch([]);
    ({ send, pages, attach, evaluate, jar, load } = await connect());
    await sleep(5000);
    await send("Browser.close");
    await new Promise((r) => browser.once("exit", r));
    check(!existsSync(join(ext, "decoy")), "the storage clean-up ran");
    check(
        existsSync(join(ext, "tantalum-container")),
        "the storage clean-up keeps containers",
        readdirSync(ext),
    );
} finally {
    browser.kill();
    server.close();
    await sleep(1000);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
    rmSync(join(profile, "..", `${profile.split("/").pop()}-ext`), {
        recursive: true,
        force: true,
    });
}
process.exit(failures ? 1 : 0);
