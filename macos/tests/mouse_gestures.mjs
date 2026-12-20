// Checks mouse gestures: launches Tantalum headless with the switch on and
// drives the mouse through DevTools. A right-button drag to the left goes
// back, a drag the browser doesn't know opens no menu, and a plain right
// click or Control-click still opens one. With the switch off, nothing
// changes from Chromium's Mac behaviour.
//
//   node macos/tests/mouse_gestures.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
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

const pageA = "data:text/html,<title>A</title>A";
// Page B logs the mouse events it gets. It cancels contextmenu so no
// browser menu opens in the headless run.
const pageB =
    "data:text/html,<title>B</title><body style='height:3000px'>B<script>" +
    "window.ev=[];for(const t of ['mousedown','mouseup','contextmenu'])" +
    "addEventListener(t,e=>{ev.push(t);if(t==='contextmenu')e.preventDefault()})" +
    "</script>";

async function runCase(label, features) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-gestures-"));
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
            ...features,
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

        const {
            result: { targetId },
        } = await send("Target.createTarget", { url: pageA });
        const {
            result: { sessionId },
        } = await send("Target.attachToTarget", { targetId, flatten: true });
        await sleep(1000);
        await send("Page.navigate", { url: pageB }, sessionId);
        await sleep(1000);

        const evaluate = async (expression) =>
            (
                await send(
                    "Runtime.evaluate",
                    { expression, returnByValue: true },
                    sessionId,
                )
            ).result?.result?.value;
        const mouse = (type, x, y, button, buttons, modifiers = 0) =>
            send(
                "Input.dispatchMouseEvent",
                { type, x, y, button, buttons, modifiers, clickCount: 1 },
                sessionId,
            );
        const events = async (fn) => {
            await evaluate("window.ev = []");
            await fn();
            await sleep(300);
            return evaluate("window.ev");
        };
        // A right-button drag through `points`, released at the last one.
        const drag = async (points) => {
            const [[x0, y0], ...rest] = points;
            await mouse("mousePressed", x0, y0, "right", 2);
            for (const [x, y] of rest)
                await mouse("mouseMoved", x, y, "right", 2);
            const [xn, yn] = points.at(-1);
            await mouse("mouseReleased", xn, yn, "right", 0);
        };

        const right = await events(async () => {
            await mouse("mousePressed", 200, 200, "right", 2);
            await mouse("mouseReleased", 200, 200, "right", 0);
        });
        const control = await events(async () => {
            await mouse("mousePressed", 200, 200, "left", 1, 2);
            await mouse("mouseReleased", 200, 200, "left", 0, 2);
        });
        const menuOnRelease =
            right?.indexOf("contextmenu") > right?.indexOf("mouseup");
        if (label === "off") {
            check(
                right?.indexOf("contextmenu") === 1,
                "off: a right click opens the menu on press, as on the Mac",
                right,
            );
            check(
                control?.includes("contextmenu"),
                "off: Control-click opens the menu",
                control,
            );
        } else {
            check(
                menuOnRelease,
                "on: a right click opens the menu when the button comes up",
                right,
            );
            check(
                control?.indexOf("contextmenu") === 1,
                "on: Control-click still opens the menu on press",
                control,
            );
            const unknown = await events(() =>
                drag([
                    [300, 400],
                    [300, 360],
                    [300, 320],
                    [300, 280],
                ]),
            );
            check(
                unknown?.[0] === "mousedown" &&
                    !unknown.includes("contextmenu"),
                "on: a drag with no gesture opens no menu",
                unknown,
            );
            await drag([
                [400, 300],
                [360, 300],
                [320, 300],
                [280, 300],
            ]);
            await sleep(1500);
            const title = await evaluate("document.title");
            check(title === "A", "on: a drag to the left goes back", title);

            const pages = async () =>
                (await send("Target.getTargets")).result.targetInfos.filter(
                    (t) => t.type === "page",
                );
            const before = (await pages()).length;
            await drag([
                [300, 200],
                [300, 240],
                [300, 280],
            ]);
            await sleep(1500);
            const after = (await pages()).length;
            check(after === before + 1, "on: a drag down opens a new tab", {
                before,
                after,
            });
            // Closing runs after the event returns; the browser must outlive it.
            await send("Target.activateTarget", { targetId });
            await sleep(500);
            await drag([
                [300, 200],
                [300, 240],
                [300, 280],
                [340, 280],
                [380, 280],
            ]);
            await sleep(1500);
            const left = await pages();
            check(
                !left.some((t) => t.targetId === targetId) &&
                    left.length === after - 1,
                "on: down then right closes the tab, and the browser keeps running",
                left.map((t) => t.url),
            );
        }
        await send("Target.closeTarget", { targetId });
        ws.close();
    } catch (e) {
        check(false, `${label}: ${e}`);
    } finally {
        browser.kill();
        await sleep(1000);
        rmSync(profile, { recursive: true, force: true });
        rmSync(home, { recursive: true, force: true });
    }
}

await runCase("off", ["--disable-features=TantalumMouseGestures"]);
// On is the default: no flag.
await runCase("on", []);
process.exit(failures ? 1 : 0);
