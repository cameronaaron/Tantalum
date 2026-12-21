// Checks chrome://tantalum-welcome and chrome://tantalum-faq in a packaged
// Tantalum: launches it headless on a throwaway profile and home folder and
// asserts that the first run opens the setup page, that both pages have their
// content and no scripts, and that Trivalent's Linux FAQ is gone on macOS.
//
//   node macos/tests/faq_page.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const port = 9300 + Math.floor(Math.random() * 600);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = mkdtempSync(join(tmpdir(), "tantalum-faq-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
const browser = spawn(
    join(app, "Contents/MacOS/Tantalum Browser"),
    [
        "--headless=new",
        // Keep the login keychain out of it: with HOME elsewhere, macOS
        // can't find it and offers to reset the user's keychain.
        "--use-mock-keychain",
        // Headless mode adds --no-first-run; --force-first-run takes precedence.
        "--force-first-run",
        `--user-data-dir=${profile}`,
        `--remote-debugging-port=${port}`,
    ],
    { stdio: "ignore", env: { ...process.env, HOME: home } },
);

let failures = 0;
const check = (ok, what, detail) => {
    console.log(
        `${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`,
    );
    if (!ok) failures++;
};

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

    // A fresh profile is a first run, which opens the setup page beside the
    // start page.
    let urls = [];
    for (
        let i = 0;
        i < 20 && !urls.some((u) => u.startsWith("chrome://tantalum-welcome"));
        i++
    ) {
        await sleep(500);
        urls = ((await send("Target.getTargets")).result?.targetInfos ?? [])
            .filter((t) => t.type === "page")
            .map((t) => t.url);
    }
    check(
        urls.some((u) => u.startsWith("chrome://tantalum-welcome")),
        "the first run opens chrome://tantalum-welcome",
        urls,
    );
    check(
        !urls.some((u) => u.startsWith("chrome://trivalent-faq")),
        "the first run does not open Trivalent's FAQ",
        urls,
    );

    const open = async (url) => {
        const {
            result: { targetId },
        } = await send("Target.createTarget", { url });
        const {
            result: { sessionId },
        } = await send("Target.attachToTarget", { targetId, flatten: true });
        await sleep(1500);
        const value = (
            await send(
                "Runtime.evaluate",
                {
                    expression: `({
        title: document.title,
        questions: document.querySelectorAll('details').length,
        steps: [...document.querySelectorAll('ol.steps a')].map((a) => a.href),
        tour: document.querySelectorAll('#tour ol.tour li').length,
        scripts: document.querySelectorAll('script').length,
        remote: [...document.querySelectorAll('[src]')].map((e) => e.src)
          .filter((s) => /^https?:/.test(s)).length,
        text: document.body ? document.body.innerText : '',
      })`,
                    returnByValue: true,
                },
                sessionId,
            )
        ).result?.result?.value;
        await send("Target.closeTarget", { targetId });
        return value ?? {};
    };

    const faq = await open("chrome://tantalum-faq");
    check(
        faq.title === "Welcome to Tantalum",
        "chrome://tantalum-faq is the Tantalum page",
        faq.title,
    );
    check(
        faq.questions >= 8,
        `the page answers its questions (${faq.questions})`,
    );
    check(
        faq.scripts === 0 && faq.remote === 0,
        "the page has no scripts and loads nothing remote",
        faq,
    );
    check(
        !/linux|flatpak|secureblue\.dev/i.test(faq.text ?? ""),
        "the page says nothing about Linux packages",
    );

    const welcome = await open("chrome://tantalum-welcome");
    check(
        welcome.title === "Set up Tantalum",
        "chrome://tantalum-welcome is the setup page",
        welcome.title,
    );
    check(
        [
            "chrome://settings/importData",
            "chrome://settings/defaultBrowser",
            "chrome://settings/appearance",
            "chrome://settings/tantalum",
            "chrome://tantalum-faq/",
        ].every((u) => welcome.steps?.includes(u)),
        "each setup step links to its settings page",
        welcome.steps,
    );
    check(welcome.tour === 5, "the tour has its five stops", welcome.tour);
    check(
        welcome.scripts === 0 && welcome.remote === 0,
        "the setup page has no scripts and loads nothing remote",
        welcome,
    );

    const old = await open("chrome://trivalent-faq");
    check(
        old.title !== "Trivalent FAQ" && !/desktop Linux/.test(old.text ?? ""),
        "chrome://trivalent-faq no longer serves Trivalent's Linux FAQ",
        old.title,
    );
    ws.close();
} catch (e) {
    check(false, String(e));
} finally {
    browser.kill();
    await sleep(1000);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
