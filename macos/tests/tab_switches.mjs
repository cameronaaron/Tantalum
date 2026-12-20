// Checks the Settings > Tantalum switches that act on tabs by themselves,
// in a packaged Tantalum, headless, on throwaway profiles and home folders:
//
// * TantalumAutoGroupTabsBySite groups loose tabs from one site, and a
//   later tab from that site joins the group instead of staying loose.
// * TantalumAutoCleanUpTabs closes background tabs left unused, and never
//   the active tab.
// * TantalumReturnToRecentTab (on by default) makes closing the active tab
//   go back to the tab used most recently, not to its neighbour.
// * TantalumPopupsAsTabs (on by default) opens a page's pop-up window as a
//   tab in the opener's window instead.
// * Control-Tab goes by recent use in a new profile (Settings > Appearance).
//   The walk needs real key presses, which headless doesn't route to menu
//   commands, so only the default is checked.
//
// The tidying switches run with short "every" and "after" parameters. Each
// also runs once turned off, where Chromium's own behaviour must remain.
//
//   node macos/tests/tab_switches.mjs ["work/test-dist/Tantalum Test.app"]
//
// Tab groups are read from Chromium's own Tab Search page, opened as a tab. The
// DevTools protocol doesn't report groups, and Tantalum refuses
// --load-extension, so a test extension can't read them either.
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

// Pages on two sites: "localhost" and "127.0.0.1".
const server = createServer((req, res) => {
  res.setHeader("content-type", "text/html");
  res.end(`<title>${req.url.slice(1)}</title>${req.url}`);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const { port: web } = server.address();
const at = (host, page) => `http://${host}:${web}/${page}`;

async function withBrowser(args, body) {
  const port = 9300 + Math.floor(Math.random() * 600);
  const profile = mkdtempSync(join(tmpdir(), "tantalum-tidy-"));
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
    const open = (url, background = true) => send("Target.createTarget", { url, background });
    const pages = async () =>
      (await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json()))
        .filter((t) => t.type === "page").map((t) => t.url);
    // Every tab's title and the title of its group ("" outside groups).
    let tabSearch;
    const groups = async () => {
      if (!tabSearch) {
        const { result: { targetId } } = await open("chrome://tab-search.top-chrome/");
        tabSearch = (await send("Target.attachToTarget", { targetId, flatten: true })).result.sessionId;
        await sleep(2000);
      }
      const r = await send("Runtime.evaluate", {
        expression: `(async () => {
          const m = await import("chrome://tab-search.top-chrome/tab_search.js");
          const { profileData: d } = await m.browserProxyFactory.getInstance().handler.getProfileData();
          const name = new Map(d.tabGroups.map((g) => [m.tokenToString(g.id), g.title]));
          return d.windows.flatMap((w) => w.tabs).map((t) =>
            [t.title, t.groupId ? name.get(m.tokenToString(t.groupId)) ?? "?" : "", t.active]);
        })()`,
        awaitPromise: true, returnByValue: true,
      }, tabSearch);
      const tabs = r.result?.result?.value ?? [];
      groups.active = tabs.filter((t) => t[2]).map((t) => t[0]).join(", ");
      return new Map(tabs.map((t) => [t[0], t[1]]));
    };
    await body({ open, pages, groups, send });
    ws.close();
  } finally {
    browser.kill();
    await sleep(500);
    rmSync(profile, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  }
}

// Grouping.
const groupOn = ["--enable-features=TantalumAutoGroupTabsBySite:every/1s"];
for (const [args, on] of [[groupOn, true], [["--disable-features=TantalumAutoGroupTabsBySite"], false]]) {
  const label = on ? "on" : "off";
  await withBrowser(args, async ({ open, groups }) => {
    await open(at("localhost", "a"));
    await open(at("localhost", "b"));
    await open(at("127.0.0.1", "c"));
    await sleep(4000);
    let g = await groups();
    check(g.size >= 3, `${label}: the Tab Search page lists the tabs (${[...g.keys()].join(", ")})`);
    if (on) {
      check(g.get("a") === "localhost" && g.get("b") === "localhost",
        `on: two localhost tabs grouped as "localhost" (a: ${g.get("a")}, b: ${g.get("b")})`);
      check(g.get("c") === "", `on: the lone 127.0.0.1 tab stays loose (${g.get("c")})`);
    } else {
      check([...g.values()].every((v) => v === ""), "off: no tab is grouped");
    }
    await open(at("localhost", "d"));
    await sleep(4000);
    g = await groups();
    if (on) {
      check(g.get("d") === "localhost", `on: a later localhost tab joins the group (${g.get("d")})`);
      const names = new Set([...g.values()].filter(Boolean));
      check(names.size === 1, `on: still one group (${[...names].join(", ")})`);
    } else {
      check(g.get("d") === "", "off: the later tab stays loose too");
    }
  });
}

// Clean Up.
const cleanOn = ["--enable-features=TantalumAutoCleanUpTabs:after/2s/every/1s"];
for (const [args, on] of [[cleanOn, true], [["--disable-features=TantalumAutoCleanUpTabs"], false]]) {
  const label = on ? "on" : "off";
  await withBrowser(args, async ({ open, pages }) => {
    await open(at("localhost", "old1"));
    await open(at("localhost", "old2"));
    const before = await pages();
    check(before.some((u) => u.endsWith("/old1")) && before.some((u) => u.endsWith("/old2")),
      `${label}: two background tabs open`);
    await sleep(5000);
    const after = await pages();
    const left = after.filter((u) => u.endsWith("/old1") || u.endsWith("/old2")).length;
    if (on) {
      check(left === 0, `on: unused background tabs closed (${left} left)`);
      check(after.length >= 1, `on: the active tab stays (${after.join(", ")})`);
    } else {
      check(left === 2, `off: nothing closed (${left} of 2 left)`);
    }
  });
}

// Closing the active tab.
for (const [args, on] of [[[], true], [["--disable-features=TantalumReturnToRecentTab"], false]]) {
  const label = on ? "on" : "off";
  await withBrowser(args, async ({ open, groups, send }) => {
    await groups(); // opens the Tab Search tab first, in the background
    const id = {};
    for (const page of ["A", "B", "C"]) {
      id[page] = (await open(at("localhost", page), false)).result.targetId;
      await sleep(300);
    }
    await send("Target.activateTarget", { targetId: id.A });
    await sleep(300);
    await send("Target.activateTarget", { targetId: id.C });
    await sleep(300);
    await groups();
    check(groups.active === "C", `${label}: C is active before closing (${groups.active})`);
    await send("Target.closeTarget", { targetId: id.C });
    await sleep(1000);
    await groups();
    const want = on ? "A" : "B";
    check(groups.active === want,
      `${label}: closing C activates ${want}, ${on ? "the tab used last" : "its neighbour"} (${groups.active})`);
  });
}

// Pop-ups as tabs. strict-popup-blocking.patch blocks every pop-up until a
// site is allowed. The test lifts that with its switch, as allowing the site
// would.
for (const [args, on] of [[[], true], [["--disable-features=TantalumPopupsAsTabs"], false]]) {
  const label = on ? "on" : "off";
  await withBrowser(["--disable-strict-popup-blocking", ...args], async ({ open, send }) => {
    const { result: { targetId } } = await open(at("localhost", "opener"), false);
    const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
    await sleep(1500);
    const r = await send("Runtime.evaluate", {
      expression: `String(window.open("${at("localhost", "popup")}", "p", "popup,width=400,height=300"))`,
      userGesture: true, returnByValue: true,
    }, sessionId);
    await sleep(1500);
    const targets = (await send("Target.getTargets")).result.targetInfos;
    const popup = targets.find((t) => t.type === "page" && t.url.endsWith("/popup"));
    check(Boolean(popup), `${label}: the page opened its pop-up (${r.result?.result?.value})`);
    if (!popup) return;
    const win = async (id) => (await send("Browser.getWindowForTarget", { targetId: id })).result?.windowId;
    const same = (await win(popup.targetId)) === (await win(targetId));
    check(same === on, `${label}: the pop-up ${on ? "is a tab in" : "has a window apart from"} the opener's window`);
  });
}

// Control-Tab by recent use is on in a new profile.
await withBrowser([], async ({ open, send }) => {
  const { result: { targetId } } = await open("chrome://settings/appearance", false);
  const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
  await sleep(2000);
  const r = await send("Runtime.evaluate", {
    expression: `new Promise((r) => chrome.settingsPrivate.getPref("browser.ctrl_tab_mru", (p) => r(p?.value)))`,
    awaitPromise: true, returnByValue: true,
  }, sessionId);
  const value = r.result?.result?.value;
  check(value === true, `Control-Tab goes by recent use in a new profile (${value})`);
});

server.close();
if (failures) {
  console.log(`${failures} failure(s)`);
  process.exit(1);
}
