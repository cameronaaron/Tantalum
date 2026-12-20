// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: node macos/tests/address_bar.mjs ["work/test-dist/Tantalum Test.app"]
//
// Checks the text the idle address bar shows in the sidebar. It opens real
// windows in the background (see window_shot.mjs) and reads the bar back
// with Apple's Vision OCR. The bar trims an http(s) URL to its host and
// elides from the start, so the registrable domain stays visible, even on a
// certificate error. Other URLs elide from the end, since the page author
// chooses that text.
//
// Needs Screen Recording permission for the terminal running it.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createTlsServer } from "node:https";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { shootWindow } from "./window_shot.mjs";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const work = mkdtempSync(join(tmpdir(), "tantalum-address-bar-"));
let failures = 0;
function check(name, ok, detail = "") {
    const shown = (!ok || process.env.VERBOSE) && detail;
    console.log(`${ok ? "ok  " : "FAIL"} ${name}${shown ? `: ${detail}` : ""}`);
    if (!ok) failures++;
}

// A blank page titled "Check", so the tab row never shows URL text.
const page = "<title>Check</title><body style='background:#fff'></body>";
const http = createServer((_, res) => res.end(page));
await new Promise((r) => http.listen(0, "127.0.0.1", r));
const httpPort = http.address().port;

// A self-signed certificate, so the page loads with a certificate error.
execFileSync(
    "openssl",
    [
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=127.0.0.1",
        "-keyout",
        join(work, "key.pem"),
        "-out",
        join(work, "cert.pem"),
    ],
    { stdio: "ignore" },
);
const tls = createTlsServer(
    {
        key: readFileSync(join(work, "key.pem")),
        cert: readFileSync(join(work, "cert.pem")),
    },
    (_, res) => res.end(page),
);
await new Promise((r) => tls.listen(0, "127.0.0.1", r));
const tlsPort = tls.address().port;

// The address bar's region of the window, as fractions measured from the top
// left: the sidebar's second toolbar row. Text elsewhere (the page, the tab
// row) must not count, since a warning page repeats the host in its body.
const BAR = { top: 0.035, bottom: 0.1, right: 0.22 };

// The text in the bar of a window opened on `url`, once the tab shows the
// page's title: the page has loaded and the bar shows its final URL.
async function windowText(label, url) {
    const { lines, tookFocus, front, after } = await shootWindow({
        app,
        work,
        label,
        url,
        ready: (ls) => ls.some((l) => /Check|Privacy error/.test(l.text)),
    });
    // Chromium brings itself to the front on a normal first start, so this
    // warning is about the harness, not the browser.
    if (tookFocus) {
        console.log(
            `warn ${label}: the test window came to the front; focus went back to ${front}`,
        );
    }
    return lines
        .filter(
            (l) =>
                l.top >= BAR.top &&
                l.bottom <= BAR.bottom &&
                l.right <= BAR.right,
        )
        .map((l) => l.text)
        .join(" ");
}

try {
    // 1. A host too long for the sidebar keeps its end in view.
    const longHost = `http://paypal.com.secure-login.verify-account.localhost:${httpPort}/`;
    const t1 = await windowText("long-host", longHost);
    // The port's digits are the very end, and OCR reads digits reliably.
    check(
        "a long host shows its end (the registrable domain)",
        t1.includes(String(httpPort)),
        JSON.stringify(t1),
    );
    check(
        "a long host loses its start",
        !/paypal\.com\.secure/.test(t1),
        JSON.stringify(t1),
    );

    // 2. A data: URL ends in text the page's author chose.
    const filler = "<!--" + "x".repeat(300) + "-->";
    const dataUrl = `data:text/html,${page}${filler}#secure.bank.com.8675309`;
    const t2 = await windowText("data-url", dataUrl);
    check("a data: URL shows its start", /data/.test(t2), JSON.stringify(t2));
    check(
        "a data: URL never shows the author's tail",
        !/ank\.c|867|5309/.test(t2),
        JSON.stringify(t2),
    );

    // 3. A certificate error shows the host too, after the "Not Secure" chip,
    //    never the path, whose tail is the author's.
    const badCert = `https://127.0.0.1:${tlsPort}/${"a".repeat(120)}/secure.bank.com.8675309`;
    const t3 = await windowText("bad-cert", badCert);
    check(
        "a certificate-error URL shows its host",
        /127\.0\.0\.1/.test(t3),
        JSON.stringify(t3),
    );
    check(
        "a certificate-error URL never shows the path's tail",
        !/ank\.c|867|5309/.test(t3),
        JSON.stringify(t3),
    );
} finally {
    http.close();
    tls.close();
    if (process.env.KEEP) console.log(`kept ${work}`);
    else rmSync(work, { recursive: true, force: true });
}

console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
