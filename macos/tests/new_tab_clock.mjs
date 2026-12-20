// Checks the new tab page: launches Tantalum headless on a throwaway
// profile and asserts that a new tab shows the current time and date, and
// that the page loads nothing from the network.
//
//   node macos/tests/new_tab_clock.mjs ["work/test-dist/Tantalum Test.app"]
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
const profile = mkdtempSync(join(tmpdir(), "tantalum-ntp-"));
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

    const {
        result: { targetId },
    } = await send("Target.createTarget", { url: "chrome://newtab" });
    const {
        result: { sessionId },
    } = await send("Target.attachToTarget", { targetId, flatten: true });
    await send("Network.enable", {}, sessionId);
    await sleep(2000);
    const page =
        (
            await send(
                "Runtime.evaluate",
                {
                    expression: `({
        url: location.href,
        hours: document.getElementById('hours')?.textContent ?? null,
        date: document.getElementById('date')?.textContent ?? null,
        expectHours: new Intl.DateTimeFormat(undefined, {hour: 'numeric', minute: '2-digit'})
          .formatToParts(new Date()).filter((p) => p.type !== 'dayPeriod')
          .map((p) => p.value).join('').trim(),
        expectDate: new Intl.DateTimeFormat(undefined,
          {weekday: 'long', month: 'long', day: 'numeric'}).format(new Date()),
        // Without a theme image the gradient must cover the whole page;
        // the theme's -64px image offset once left a flat strip on the right.
        background: (() => { const c = getComputedStyle(document.documentElement);
          return {position: c.backgroundPosition, image: c.backgroundImage.slice(0, 15)}; })(),
        remote: performance.getEntriesByType('resource').map((e) => e.name)
          .filter((n) => /^https?:/.test(n)),
      })`,
                    returnByValue: true,
                },
                sessionId,
            )
        ).result?.result?.value ?? {};
    check(
        /^chrome:\/\/new-tab-page-third-party/.test(page.url ?? ""),
        "a new tab opens the local new tab page",
        page.url,
    );
    check(
        !!page.hours && page.hours === page.expectHours,
        `the page shows the time (${page.hours})`,
        page,
    );
    check(
        !!page.date && page.date === page.expectDate,
        `the page shows the date (${page.date})`,
        page,
    );
    check(
        page.background?.image?.startsWith("radial-gradient") &&
            page.background.position
                .split(",")
                .every((p) => p.trim() === "0px 0px"),
        "the gradient covers the page from its corner",
        page.background,
    );
    // In light mode a dark floor shade looked like a smudge on white.
    await send(
        "Emulation.setEmulatedMedia",
        { features: [{ name: "prefers-color-scheme", value: "light" }] },
        sessionId,
    );
    const lightImage = (
        await send(
            "Runtime.evaluate",
            {
                expression:
                    "getComputedStyle(document.documentElement).backgroundImage",
                returnByValue: true,
            },
            sessionId,
        )
    ).result?.result?.value;
    check(
        typeof lightImage === "string" &&
            !lightImage.includes("rgba(0, 0, 0, 0.16)"),
        "in light mode the page has no dark shade",
        lightImage,
    );
    check(
        (page.remote ?? []).length === 0,
        "the page loads nothing from the network",
        page.remote,
    );
    await send("Target.closeTarget", { targetId });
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
