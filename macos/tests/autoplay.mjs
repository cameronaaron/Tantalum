// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/autoplay.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks when a page may start sound in a packaged Tantalum. It runs headless
// on throwaway profiles and home folders. The page holds an unmuted <audio>,
// and play() is called from a script with no user gesture, after a real
// click sent over the DevTools protocol (which gives the document activation).
//
// * With TantalumBlockAutoplay off, play() is refused before a click and
//   allowed after one, as in Chromium.
// * With it on, the default, play() is refused even after a click, and
//   allowed when the call itself has a user gesture.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (ok, what) => {
    console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
    if (!ok) failures++;
};

// One second of quiet 8 kHz mono 8-bit PCM: audible as far as the autoplay
// policy is concerned (not muted), silent to anyone nearby.
function wav() {
    const n = 8000;
    const b = Buffer.alloc(44 + n);
    b.write("RIFF", 0);
    b.writeUInt32LE(36 + n, 4);
    b.write("WAVEfmt ", 8);
    b.writeUInt32LE(16, 16);
    b.writeUInt16LE(1, 20);
    b.writeUInt16LE(1, 22);
    b.writeUInt32LE(8000, 24);
    b.writeUInt32LE(8000, 28);
    b.writeUInt16LE(1, 32);
    b.writeUInt16LE(8, 34);
    b.write("data", 36);
    b.writeUInt32LE(n, 40);
    b.fill(128, 44);
    return b;
}
const server = createServer((req, res) => {
    if (req.url === "/tone.wav") {
        res.setHeader("content-type", "audio/wav");
        res.end(wav());
        return;
    }
    res.setHeader("content-type", "text/html");
    res.end(
        `<title>player</title><audio src="/tone.wav" preload="auto"></audio>` +
            `<div style="position:fixed;inset:0">click here</div>`,
    );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { port: web } = server.address();

const PLAY = `new Promise((done) => {
    const a = document.querySelector("audio");
    a.play().then(() => done("played"), (e) => done(e.name));
    setTimeout(() => done("timeout"), 5000);
})`;

// Returns what play() answered, after a click on the page if `click`, and
// with a user gesture on the call itself if `gesture`.
async function play(args, { click, gesture }) {
    const port = 9300 + Math.floor(Math.random() * 600);
    const profile = mkdtempSync(join(tmpdir(), "tantalum-autoplay-"));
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
            "--window-size=1000,700",
            ...args,
            `http://127.0.0.1:${web}/`,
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
        let page;
        for (let i = 0; i < 40 && !page; i++) {
            await sleep(250);
            page = (await send("Target.getTargets")).result.targetInfos.find(
                (t) => t.type === "page" && t.title === "player",
            );
        }
        if (!page) throw new Error("the page never loaded");
        const { sessionId } = (
            await send("Target.attachToTarget", {
                targetId: page.targetId,
                flatten: true,
            })
        ).result;
        await sleep(1000);
        if (click) {
            for (const type of ["mousePressed", "mouseReleased"]) {
                await send(
                    "Input.dispatchMouseEvent",
                    { type, x: 200, y: 200, button: "left", clickCount: 1 },
                    sessionId,
                );
            }
            // Past the click's transient activation (5 s), so only the
            // document's sticky activation is left.
            await sleep(6000);
        }
        const r = await send(
            "Runtime.evaluate",
            {
                expression: PLAY,
                awaitPromise: true,
                returnByValue: true,
                userGesture: gesture,
            },
            sessionId,
        );
        ws.close();
        return r.result?.result?.value ?? JSON.stringify(r);
    } finally {
        browser.kill();
        await sleep(500);
        rmSync(profile, { recursive: true, force: true });
        rmSync(home, { recursive: true, force: true });
    }
}

// Blocking is on by default, so the "on" runs pass no flag.
const ON = [];
const OFF = ["--disable-features=TantalumBlockAutoplay"];
let r = await play(OFF, { click: false, gesture: false });
check(
    r === "NotAllowedError",
    `blocking off: no sound before any click (${r})`,
);
r = await play(OFF, { click: true, gesture: false });
check(
    r === "played",
    `blocking off: sound allowed after a click on the page (${r})`,
);
r = await play(ON, { click: true, gesture: false });
check(
    r === "NotAllowedError",
    `blocking on by default: no sound even after a click on the page (${r})`,
);
r = await play(ON, { click: false, gesture: true });
check(r === "played", `blocking on: sound when the call is the gesture (${r})`);

server.close();
console.log(failures ? `${failures} failed` : "all ok");
process.exit(failures ? 1 : 0);
