// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Opens a packaged Tantalum on a fresh profile and home folder in the
// background, shoots its window and reads the text in it. Use it for native UI
// checks that a page-level test cannot see. Needs Screen Recording permission
// for the terminal running it.
//
// It starts the browser binary itself, not the launcher, which passes only
// allow-listed switches and drops --use-mock-keychain. Without that flag a
// throwaway home folder has no keychain, so the profile can't be encrypted and
// macOS may ask the user to reset theirs. `open -g` can only start an app
// bundle, so a small wrapper app in the test's folder runs the binary.
//
// A window can still take focus: Chromium activates itself when it shows the
// first window of a normal start (NativeWidgetNSWindowBridge::SetVisibilityState),
// whatever `open -g` asked. These checks run only with TANTALUM_WINDOW_TESTS=1,
// when the user is not typing, and focus goes back to the app that had it.

import { execFile, execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const here = dirname(fileURLToPath(import.meta.url));
const run = promisify(execFile);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// One line per piece of text Vision read: its box as fractions of the window
// from the top left, and the text.
function parse(stdout) {
    return stdout
        .split("\n")
        .filter(Boolean)
        .map((line) => {
            const [box, text = ""] = line.split("\t");
            const [left, top, right, bottom] = box.split(" ").map(Number);
            return { left, top, right, bottom, text };
        });
}

const WRAPPER_ID = "dev.tantalum.window-test";

// A wrapper app in `work` that runs `app`'s browser binary with every
// argument it is given.
function wrapperFor(app, work) {
    const wrapper = join(work, "TantalumTest.app");
    if (existsSync(wrapper)) return wrapper;
    mkdirSync(join(wrapper, "Contents", "MacOS"), { recursive: true });
    writeFileSync(
        join(wrapper, "Contents", "Info.plist"),
        `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>run</string>
<key>CFBundleIdentifier</key><string>${WRAPPER_ID}</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
`,
    );
    const run = join(wrapper, "Contents", "MacOS", "run");
    const browser = join(
        app,
        "Contents",
        "MacOS",
        "Tantalum Browser",
    ).replaceAll("'", "'\\''");
    writeFileSync(run, `#!/bin/sh\nexec '${browser}' "$@"\n`);
    chmodSync(run, 0o755);
    return wrapper;
}

// The frontmost app, to check a test window never took focus.
export function frontApp() {
    const asn = execFileSync("lsappinfo", ["front"], {
        encoding: "utf8",
    }).trim();
    const info = execFileSync("lsappinfo", ["info", "-only", "bundleID", asn], {
        encoding: "utf8",
    });
    return info.match(/bundleID="([^"]*)"/)?.[1] ?? asn;
}

// Reactivates the app with bundle ID `id` if a test window took its place.
function giveFocusBack(id) {
    if (frontApp() !== id && /^[\w.-]+$/.test(id)) {
        try {
            execFileSync("open", ["-b", id]);
        } catch {
            // Nothing more to do; the check reports it.
        }
    }
}

// Opens `url` and shoots the window until `ready(lines)` holds (or about 30
// seconds pass), then once more a second later. Runs the helpers without
// blocking, so servers in the calling test keep answering the browser.
// `prefs`, if given, is the new profile's Default/Preferences. Returns
// { png, lines } of the last shot, and `tookFocus`: whether the test window
// was ever seen in front (callers report it as a warning).
export async function shootWindow({
    app,
    work,
    label,
    url,
    prefs,
    ready = () => true,
}) {
    if (process.env.TANTALUM_WINDOW_TESTS !== "1") {
        throw new Error(
            "window checks can take focus: run with TANTALUM_WINDOW_TESTS=1 while the Mac is not in use",
        );
    }
    const profile = join(work, `profile-${label}`);
    const home = join(work, `home-${label}`);
    mkdirSync(join(profile, "Default"), { recursive: true });
    mkdirSync(home, { recursive: true });
    if (prefs)
        writeFileSync(
            join(profile, "Default", "Preferences"),
            JSON.stringify(prefs),
        );
    const png = join(work, `${label}.png`);
    const front = frontApp();
    execFileSync("open", [
        "-g",
        "-n",
        "-a",
        wrapperFor(app, work),
        "--env",
        `HOME=${home}`,
        "--args",
        `--user-data-dir=${profile}`,
        "--use-mock-keychain",
        "--no-first-run",
        "--no-default-browser-check",
        url,
    ]);
    const pidsOf = () =>
        execFileSync("ps", ["-Ao", "pid=,args="], { encoding: "utf8" })
            .split("\n")
            .filter((l) => l.includes(`--user-data-dir=${profile}`))
            .map((l) => l.trim().split(/\s+/)[0]);
    const shoot = async () =>
        parse(
            (
                await run("swift", [
                    join(here, "window_text.swift"),
                    png,
                    ...pidsOf(),
                ])
            ).stdout,
        );
    // Whether the test window was ever in front, and the last app seen there.
    let tookFocus = false;
    let after = front;
    const watchFocus = () => {
        after = frontApp();
        if (after === WRAPPER_ID) tookFocus = true;
        giveFocusBack(front);
    };
    try {
        let lines = [];
        for (let i = 0; i < 60 && !(lines.length && ready(lines)); i++) {
            await sleep(500);
            if (pidsOf().length === 0) continue;
            watchFocus();
            try {
                lines = await shoot();
            } catch {
                // No window yet.
            }
        }
        await sleep(1000);
        lines = await shoot();
        watchFocus();
        return { png, lines, tookFocus, front, after };
    } finally {
        for (const pid of pidsOf()) {
            try {
                process.kill(Number(pid));
            } catch {
                // Already gone.
            }
        }
        await sleep(1000);
    }
}

// Runs image_probe.swift and returns its output lines.
export async function probe(...args) {
    return (
        await run("swift", [join(here, "image_probe.swift"), ...args])
    ).stdout
        .trim()
        .split("\n");
}
