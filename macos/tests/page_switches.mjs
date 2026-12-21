// Checks two Settings > Tantalum switches in a packaged Tantalum, headless,
// on throwaway profiles and home folders:
//
// * TantalumAdaptiveDarkMode darkens a light page only while the browser
//   is dark, and never forces a page that declares its own dark scheme.
//   View > Darken This Site turns it off for one site, which is kept as a
//   block on the auto-dark-web-content site setting (pref key
//   auto_dark_web_content).
// * TantalumMiddleClickAutoscroll lets a middle click and a pointer move
//   scroll a page, and only when it is on.
//
//   node macos/tests/page_switches.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inflateSync } from "node:zlib";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures++;
};

// The light grey both test pages paint, and a page that declares a dark
// scheme of its own but still paints it (so forcing would darken it).
const LIGHT = 250;
const plainPage = `data:text/html,<body style="margin:0;background:rgb(${LIGHT},${LIGHT},${LIGHT})">plain</body>`;
const ownSchemePage = `data:text/html,<meta name="color-scheme" content="light dark"><body style="margin:0;background:rgb(${LIGHT},${LIGHT},${LIGHT})">own scheme</body>`;
const tallPage = `data:text/html,<body style="margin:0;height:6000px">tall</body>`;

// Reads one pixel of an 8-bit, non-interlaced RGB or RGBA PNG.
function pngPixel(buf, x, y) {
  let pos = 8;
  let width, height, channels;
  const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos);
    const type = buf.toString("ascii", pos + 4, pos + 8);
    const data = buf.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      if (data[8] !== 8 || data[12] !== 0) throw new Error("unsupported PNG");
      channels = { 2: 3, 6: 4 }[data[9]];
      if (!channels) throw new Error("unsupported PNG colour type");
    } else if (type === "IDAT") {
      idat.push(data);
    }
    pos += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const rows = [];
  let prev = Buffer.alloc(stride);
  for (let r = 0; r < height; r++) {
    const filter = raw[r * (stride + 1)];
    const line = Buffer.from(raw.subarray(r * (stride + 1) + 1, (r + 1) * (stride + 1)));
    for (let i = 0; i < stride; i++) {
      const a = i >= channels ? line[i - channels] : 0;
      const b = prev[i];
      const c = i >= channels ? prev[i - channels] : 0;
      const p = a + b - c;
      const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      line[i] = (line[i] + [0, a, b, (a + b) >> 1, paeth][filter]) & 0xff;
    }
    rows.push(line);
    prev = line;
  }
  const o = x * channels;
  return [rows[y][o], rows[y][o + 1], rows[y][o + 2]];
}

// Starts the browser with `args` (and `prefs` seeded into the profile), runs
// `body(open)` and shuts it down; `open(url)` returns helpers for a new tab
// showing `url`.
async function withBrowser(args, body, prefs) {
  const port = 9300 + Math.floor(Math.random() * 600);
  const profile = mkdtempSync(join(tmpdir(), "tantalum-switches-"));
  if (prefs) {
    mkdirSync(join(profile, "Default"));
    writeFileSync(join(profile, "Default", "Preferences"), JSON.stringify(prefs));
  }
  const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
  const browser = spawn(join(app, "Contents/MacOS/Tantalum Browser"), [
    "--headless=new",
    // Keep the login keychain out of it: with HOME elsewhere, macOS
    // can't find it and offers to reset the user's keychain.
    "--use-mock-keychain",
    `--user-data-dir=${profile}`,
    `--remote-debugging-port=${port}`,
    ...args,
    "about:blank",
  ], { stdio: "ignore", env: { ...process.env, HOME: home } });
  try {
    let version;
    for (let i = 0; i < 60 && !version; i++) {
      await sleep(500);
      version = await fetch(`http://127.0.0.1:${port}/json/version`).then((r) => r.json(), () => undefined);
    }
    if (!version) throw new Error("the browser never opened its debugging port");
    const ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((r) => ws.addEventListener("open", r));
    let id = 0;
    const pending = new Map();
    ws.addEventListener("message", (m) => {
      const msg = JSON.parse(m.data);
      if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    });
    const send = (method, params = {}, sessionId) => new Promise((r) => {
      const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params, sessionId }));
    });
    const open = async (url) => {
      const { result: { targetId } } = await send("Target.createTarget", { url });
      const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
      await sleep(1500);
      return {
        pixel: async () => {
          const shot = await send("Page.captureScreenshot", {
            format: "png", clip: { x: 20, y: 40, width: 4, height: 4, scale: 1 },
          }, sessionId);
          return pngPixel(Buffer.from(shot.result.data, "base64"), 1, 1);
        },
        mouse: (params) => send("Input.dispatchMouseEvent", params, sessionId),
        eval: async (expression) =>
          (await send("Runtime.evaluate", { expression, returnByValue: true }, sessionId)).result?.result?.value,
      };
    };
    await body(open);
    ws.close();
  } finally {
    browser.kill();
    await sleep(500);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  }
}

const isDark = ([r, g, b]) => r + g + b < 3 * 128;
const middleClickScrolls = async (open) => {
  const tab = await open(tallPage);
  await tab.mouse({ type: "mouseMoved", x: 200, y: 150 });
  await tab.mouse({ type: "mousePressed", x: 200, y: 150, button: "middle", buttons: 4, clickCount: 1 });
  await tab.mouse({ type: "mouseReleased", x: 200, y: 150, button: "middle", buttons: 0, clickCount: 1 });
  await tab.mouse({ type: "mouseMoved", x: 200, y: 400 });
  await sleep(1500);
  return (await tab.eval("window.scrollY")) > 0;
};

// Both switches on (their default), the browser dark.
await withBrowser(["--force-dark-mode"], async (open) => {
  const plainTab = await open(plainPage);
  // Precondition: without it the darkening checks prove nothing.
  check(await plainTab.eval("matchMedia('(prefers-color-scheme: dark)').matches"),
    "--force-dark-mode makes pages prefer dark");
  const plain = await plainTab.pixel();
  check(isDark(plain), `a light page is darkened while the browser is dark (${plain})`);
  const own = await (await open(ownSchemePage)).pixel();
  check(!isDark(own), `a page with its own dark scheme is not forced (${own})`);
  check(await middleClickScrolls(open), "middle click and move scrolls the page");
});

// Both switches off, the browser dark: nothing changes.
await withBrowser([
  "--force-dark-mode",
  "--disable-features=TantalumAdaptiveDarkMode,TantalumMiddleClickAutoscroll",
], async (open) => {
  const plain = await (await open(plainPage)).pixel();
  check(!isDark(plain), `with the switch off a light page stays light (${plain})`);
  check(!(await middleClickScrolls(open)), "with the switch off a middle click does not scroll");
});

// A site where View > Darken This Site was turned off stays light; the
// same page on another host is still darkened.
const server = createServer((req, res) => {
  res.writeHead(200, { "content-type": "text/html" });
  res.end(`<body style="margin:0;background:rgb(${LIGHT},${LIGHT},${LIGHT})">site</body>`);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const webPort = server.address().port;
await withBrowser(["--force-dark-mode"], async (open) => {
  const kept = await (await open(`http://127.0.0.1:${webPort}/`)).pixel();
  check(!isDark(kept), `a site with Darken This Site off stays light (${kept})`);
  const other = await (await open(`http://localhost:${webPort}/`)).pixel();
  check(isDark(other), `another site is still darkened (${other})`);
}, {
  profile: {
    content_settings: {
      exceptions: {
        auto_dark_web_content: {
          [`http://127.0.0.1:${webPort},*`]: { setting: 2 },
        },
      },
    },
  },
});
server.close();

// Dark mode switch on, the browser set to Light (whatever the Mac's
// appearance): nothing to adapt to.
const LIGHT_MODE = { browser: { theme: { color_scheme2: 1 } } };
await withBrowser(["--enable-features=TantalumAdaptiveDarkMode"], async (open) => {
  const plainTab = await open(plainPage);
  check(!(await plainTab.eval("matchMedia('(prefers-color-scheme: dark)').matches")),
    "with the browser set to Light pages prefer light");
  const plain = await plainTab.pixel();
  check(!isDark(plain), `while the browser is light a light page stays light (${plain})`);
}, LIGHT_MODE);

if (failures) {
  console.log(`${failures} check(s) failed`);
  process.exit(1);
}
console.log("all checks passed");
