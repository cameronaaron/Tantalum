// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/translation_update_checks.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks that with on-device translation switched on, Tantalum names
// TranslateKit and its language packs to the update server only when
// translation asks for them, never in the periodic background check, so the
// server is not told which languages are installed. Runs a packaged Tantalum
// headless on a throwaway profile and home folder, with the component
// updater pointed at a local server that records each request
// (--component-updater=url-source=...). Nothing leaves the Mac.
//
// 1. A profile whose Local State marks TranslateKit and the English-French
//    pack as registered, switch on, fast checks: the background checks
//    (X-Goog-Update-Interactivity: bg) name only "allow" and Widevine
//    components from macos/components.toml, never TranslateKit or a pack.
// 2. The page asks for a French-to-English translator: a foreground
//    request names TranslateKit, so translation can still fetch its engine
//    when it needs it.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import {
    mkdirSync,
    mkdtempSync,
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

const TRANSLATE_KIT = "lbimbicckdokpoicboneldipejkhjgdg";
const WIDEVINE = "oimompecagnajdejgnnjijobebaeigek";
// The components background checks may name: the "allow" entries.
const reviewed = readFileSync(
    new URL("../components.toml", import.meta.url),
    "utf8",
);
const allowed = new Set([WIDEVINE]);
for (const block of reviewed.split("[[component]]")) {
    const id = block.match(/^id = "([a-p]{32})"/m)?.[1];
    if (id && /^decision = "allow"/m.test(block)) allowed.add(id);
}

// The update server: records each request's interactivity and app IDs, and
// answers with nothing usable, so no component installs.
const requests = [];
const updates = createServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
        let ids = [];
        try {
            ids = JSON.parse(body).request.apps.map((a) => a.appid);
        } catch {
            // Not an update request.
        }
        requests.push({
            mode: req.headers["x-goog-update-interactivity"] ?? "?",
            ids,
        });
        res.statusCode = 503;
        res.end();
    });
});
await new Promise((r) => updates.listen(0, "127.0.0.1", r));
const updateUrl = `http://127.0.0.1:${updates.address().port}/service/update2/json`;

const pages = createServer((req, res) => {
    res.setHeader("content-type", "text/html");
    res.end(`<!doctype html><html lang="fr"><title>t</title><p>Bonjour</p>`);
});
await new Promise((r) => pages.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${pages.address().port}/`;

const profile = mkdtempSync(join(tmpdir(), "tantalum-odt-checks-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
// TranslateKit and the English-French pack, registered by an earlier start.
writeFileSync(
    join(profile, "Local State"),
    JSON.stringify({
        on_device_translation: {
            translate_kit_registered: true,
            translate_kit_packages: { en_fr_registered: true },
        },
    }),
);
// Let the test page use the Translator API.
mkdirSync(join(profile, "Default"));
writeFileSync(
    join(profile, "Default", "Preferences"),
    JSON.stringify({ on_device_translation: { translator_api_allowed: true } }),
);

const port = 9300 + Math.floor(Math.random() * 600);
const browser = spawn(
    join(app, "Contents/MacOS/Tantalum Browser"),
    [
        "--headless=new",
        // Keep the login keychain out of it: with HOME elsewhere, macOS
        // can't find it and offers to reset the user's keychain.
        "--use-mock-keychain",
        `--user-data-dir=${profile}`,
        `--remote-debugging-port=${port}`,
        "--enable-features=TantalumOnDeviceTranslation",
        `--component-updater=fast-update,url-source=${updateUrl}`,
        url,
    ],
    { stdio: "ignore", env: { ...process.env, HOME: home } },
);
try {
    // 1. Background checks start about ten seconds after launch.
    for (let i = 0; i < 90 && !requests.some((r) => r.mode === "bg"); i++)
        await sleep(500);
    await sleep(5000);
    const background = requests.filter((r) => r.mode === "bg");
    check(
        background.length > 0,
        "the browser made a background update check",
        requests,
    );
    const named = [...new Set(background.flatMap((r) => r.ids))];
    check(
        !named.includes(TRANSLATE_KIT),
        "background checks do not name TranslateKit",
        named,
    );
    const others = named.filter((id) => !allowed.has(id));
    check(
        others.length === 0,
        "background checks name only allowed components, so no language pack",
        others,
    );

    // 2. Translation asks for its engine.
    let target;
    for (let i = 0; i < 40 && !target; i++) {
        await sleep(250);
        const list = await fetch(`http://127.0.0.1:${port}/json/list`).then(
            (r) => r.json(),
            () => [],
        );
        target = list.find((t) => t.type === "page" && t.url === url);
    }
    if (!target) throw new Error("the page never opened");
    const ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((r) => ws.addEventListener("open", r));
    ws.send(
        JSON.stringify({
            id: 1,
            method: "Runtime.evaluate",
            params: {
                expression: `Translator.create({ sourceLanguage: "fr", targetLanguage: "en" }).catch(() => {}); 1`,
                userGesture: true,
            },
        }),
    );
    const askedFor = () =>
        requests.some((r) => r.mode !== "bg" && r.ids.includes(TRANSLATE_KIT));
    for (let i = 0; i < 60 && !askedFor(); i++) await sleep(500);
    ws.close();
    check(
        askedFor(),
        "asking for a translator makes a foreground request for TranslateKit",
        requests.filter((r) => r.mode !== "bg"),
    );
} catch (e) {
    check(false, String(e));
} finally {
    browser.kill();
    await sleep(500);
    updates.close();
    pages.close();
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
}
console.log(failures ? `${failures} failed` : "all ok");
process.exit(failures ? 1 : 0);
