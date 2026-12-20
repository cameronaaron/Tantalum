// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/page_card.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks the sidebar look in a real window opened in the background: with
// the toolbar in the sidebar, a single page is a card with the same gap on
// its top, right and bottom and every corner rounded, and the toolbar block
// at the top of the sidebar is the same surface as the tabs below it.
//
// Needs Screen Recording permission for the terminal running it.

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { probe, shootWindow } from "./window_shot.mjs";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const work = mkdtempSync(join(tmpdir(), "tantalum-page-card-"));
let failures = 0;
function check(name, ok, detail = "") {
    const shown = (!ok || process.env.VERBOSE) && detail;
    console.log(`${ok ? "ok  " : "FAIL"} ${name}${shown ? `: ${detail}` : ""}`);
    if (!ok) failures++;
}

// A page of one colour no theme uses, so its box can be found in the shot.
const PAGE = "ff00ff";
const url = `data:text/html,<title>Check</title><body style="margin:0;background:%23${PAGE}"></body>`;

// Shoots a window and checks the card's geometry; returns the shot.
async function checkCard(label, prefs) {
    const { png, lines, tookFocus, front, after } = await shootWindow({
        app,
        work,
        label,
        url,
        prefs,
        ready: (ls) => ls.some((l) => /Check/.test(l.text)),
    });
    // Chromium brings itself to the front on a normal first start, so this
    // warning is about the harness, not the browser.
    if (tookFocus) {
        console.log(
            `warn ${label}: the test window came to the front; focus went back to ${front}`,
        );
    }
    // An infobar would push the page down and spoil the gaps.
    check(
        `${label}: no infobar`,
        !lines.some((l) => /Relaunch/.test(l.text)),
        JSON.stringify(lines.map((l) => l.text)),
    );
    const [size, cornersLine] = await probe("bbox", png, PAGE);
    const [width, height, left, top, right, bottom] = size
        .split(" ")
        .map(Number);
    const gaps = {
        top,
        right: width - 1 - right,
        bottom: height - 1 - bottom,
        left,
    };
    const detail = JSON.stringify(gaps);
    // 8 points of gap: 8 to 24 pixels covers 1x to 3x displays.
    const inRange = (g) => g >= 8 && g <= 24;
    check(`${label}: the page has a gap on its top`, inRange(gaps.top), detail);
    check(
        `${label}: the page has a gap on its right`,
        inRange(gaps.right),
        detail,
    );
    check(
        `${label}: the page has a gap at its bottom`,
        inRange(gaps.bottom),
        detail,
    );
    check(
        `${label}: the top, right and bottom gaps are equal`,
        Math.max(gaps.top, gaps.right, gaps.bottom) -
            Math.min(gaps.top, gaps.right, gaps.bottom) <=
            2,
        detail,
    );
    check(
        `${label}: the sidebar is on the page's left`,
        gaps.left > 100,
        detail,
    );
    check(
        `${label}: every corner of the page is rounded`,
        cornersLine === "corners 0",
        cornersLine,
    );
    return { png, top, bottom };
}

try {
    // Gradient themes are on by default; plain is the glass path.
    const { png, top, bottom } = await checkCard("plain", {
        tantalum: { theme: { gradient_enabled: false } },
    });

    // The sidebar's own colour, a few pixels in from the window's left edge:
    // once level with the toolbar's second row (the address bar), once well
    // down among the tabs. The toolbar block must not be a separate slab.
    const x = 4;
    const toolbarY = Math.round(top + (bottom - top) * 0.03);
    const tabsY = Math.round(top + (bottom - top) * 0.6);
    const [inToolbar, inTabs] = await probe(
        "pixel",
        png,
        String(x),
        String(toolbarY),
        String(x),
        String(tabsY),
    );
    check(
        "plain: the toolbar block is the sidebar's surface",
        inToolbar === inTabs,
        JSON.stringify({ inToolbar, inTabs }),
    );

    // A gradient theme turns Apple's glass off, the path where Chromium never
    // rounded the page itself.
    await checkCard("gradient", {
        browser: { theme: { user_color2: -2543579 } },
        tantalum: { theme: { gradient_enabled: true, gradient_grain: false } },
    });
} finally {
    if (process.env.KEEP) console.log(`kept ${work}`);
    else rmSync(work, { recursive: true, force: true });
}

console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
