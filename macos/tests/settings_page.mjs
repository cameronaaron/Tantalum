// Checks Settings > Tantalum in a packaged Tantalum: launches it headless on
// a throwaway profile and home folder, opens chrome://settings/tantalum and
// asserts that the page read its settings through the launcher, and that it
// ran the launcher, not a second browser.
//
//   node macos/tests/settings_page.mjs ["work/test-dist/Tantalum Test.app"]
//
// The first build ran the browser binary with the launcher's arguments, so
// every visit to the page started a stray browser on the default profile and
// the page said it couldn't read its settings; both are checked here.
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const port = 9300 + Math.floor(Math.random() * 600);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = mkdtempSync(join(tmpdir(), "tantalum-settings-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
const browser = spawn(join(app, "Contents/MacOS/Tantalum Browser"), [
  "--headless=new",
  // Keep the login keychain out of it: with HOME elsewhere, macOS
  // can't find it and offers to reset the user's keychain.
  "--use-mock-keychain",
  `--user-data-dir=${profile}`,
  `--remote-debugging-port=${port}`,
  "about:blank",
], { stdio: "ignore", env: { ...process.env, HOME: home } });

let failures = 0;
const check = (ok, what, detail) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`);
  if (!ok) failures++;
};

// Browser processes started with a launcher-only argument: a second browser.
const strayBrowsers = () =>
  execFileSync("ps", ["-Ao", "pid=,args="], { encoding: "utf8" })
    .split("\n")
    .filter((line) => /Tantalum Browser --tantalum-/.test(line));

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

  const { result: { targetId } } = await send("Target.createTarget", { url: "chrome://settings/tantalum" });
  const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
  const ev = async (expression) =>
    (await send("Runtime.evaluate", { expression, returnByValue: true }, sessionId)).result?.result?.value;
  const pageState = `(() => {
    const all = (root, sel, out = []) => {
      root.querySelectorAll(sel).forEach((e) => out.push(e));
      root.querySelectorAll('*').forEach((e) => e.shadowRoot && all(e.shadowRoot, sel, out));
      return out;
    };
    const page = all(document, 'settings-tantalum-page')[0];
    if (!page) return null;
    const root = page.shadowRoot ?? page;
    // Text through every nested shadow root, as a person would read it.
    const text = (node) => [...node.childNodes].map((c) =>
      c.nodeType === Node.TEXT_NODE ? c.textContent
        : (c.shadowRoot ? text(c.shadowRoot) : '') + text(c)).join(' ');
    return {
      toggles: all(root, 'cr-toggle').length,
      text: text(root).replace(/\\s+/g, ' '),
    };
  })()`;
  let state = null;
  for (let i = 0; i < 40 && !(state && state.toggles > 0); i++) {
    await sleep(500);
    state = await ev(pageState);
  }
  check(state !== null, "chrome://settings/tantalum shows the Tantalum page");
  check((state?.toggles ?? 0) >= 5, `the page lists its switches (${state?.toggles ?? 0} toggles)`);
  check(!/couldn.t read its settings/.test(state?.text ?? ""), "the page read its settings");
  check(/Move in/i.test(state?.text ?? ""), "the page offers moving in from other browsers");
  // Every switch in macos/settings.toml is on the page, by its label.
  const labels = [...readFileSync(new URL("../settings.toml", import.meta.url), "utf8")
    .matchAll(/^label = ("(?:[^"\\]|\\.)*")$/gm)].map((m) => JSON.parse(m[1]).replace(/\s+/g, " "));
  const missing = labels.filter((l) => !(state?.text ?? "").includes(l));
  check(labels.length > 0 && missing.length === 0, `every switch in settings.toml is listed (${labels.length})`, missing);
  check(strayBrowsers().length === 0, "the page ran the launcher, not a second browser");
  // New profiles start with the gradient theme on.
  const gradient = (await send("Runtime.evaluate", {
    expression: `new Promise((r) => chrome.settingsPrivate.getPref(
      'tantalum.theme.gradient_enabled', (p) => r(p?.value ?? null)))`,
    awaitPromise: true, returnByValue: true,
  }, sessionId)).result?.result?.value;
  check(gradient === true, "a new profile has the gradient theme on", gradient);
  await send("Target.closeTarget", { targetId });

  // Settings > Languages: the display-language choice needs the page's
  // languages handler, which upstream installs only on Windows and ChromeOS.
  // Without it the page's language model never loads and it lists nothing.
  const lang = await send("Target.createTarget", { url: "chrome://settings/languages" });
  const langSession = (await send("Target.attachToTarget", { targetId: lang.result.targetId, flatten: true })).result.sessionId;
  let enabled = 0;
  for (let i = 0; i < 40 && !enabled; i++) {
    await sleep(500);
    enabled = (await send("Runtime.evaluate", { expression: `(() => {
      const all = (root, sel, out = []) => {
        root.querySelectorAll(sel).forEach((e) => out.push(e));
        root.querySelectorAll('*').forEach((e) => e.shadowRoot && all(e.shadowRoot, sel, out));
        return out;
      };
      return all(document, 'settings-languages-page')[0]?.enabledLanguages_?.length ?? 0;
    })()`, returnByValue: true }, langSession)).result?.result?.value ?? 0;
  }
  check(enabled > 0, `Settings > Languages loads its languages (${enabled} listed)`);
  await send("Target.closeTarget", { targetId: lang.result.targetId });
  ws.close();
} catch (e) {
  check(false, String(e));
} finally {
  for (const line of strayBrowsers()) {
    const pid = Number(line.trim().split(/\s+/)[0]);
    if (pid) process.kill(pid);
  }
  browser.kill();
  await sleep(1000);
  rmSync(profile, { recursive: true, force: true });
  rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
