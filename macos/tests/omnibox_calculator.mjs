// Checks the local calculator in a packaged Tantalum. It launches the app
// headless on a throwaway profile, types into chrome://omnibox (Chromium's
// autocomplete debug page, which runs the real autocomplete controller) and
// asserts on the final result.
//
//   node macos/tests/omnibox_calculator.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const port = 9300 + Math.floor(Math.random() * 600);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = mkdtempSync(join(tmpdir(), "tantalum-calc-"));
// Debug pages are off by default; only this throwaway profile turns them on.
writeFileSync(join(profile, "Local State"), JSON.stringify({ internal_only_uis_enabled: true }));
const browser = spawn(join(app, "Contents/MacOS/Tantalum Browser"), [
  "--headless=new",
  // Keep the login keychain out of it: with HOME elsewhere, macOS
  // can't find it and offers to reset the user's keychain.
  "--use-mock-keychain",
  `--user-data-dir=${profile}`,
  `--remote-debugging-port=${port}`,
  "about:blank",
], { stdio: "ignore" });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures++;
};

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

  // The calculator rows of the combined result for `text`: each row is the
  // cell texts of one <tr> in the first output table (the final result).
  const calculatorRows = async (text) => {
    const { result: { targetId } } = await send("Target.createTarget", { url: "chrome://omnibox" });
    const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
    const ev = async (expression) =>
      (await send("Runtime.evaluate", { expression, returnByValue: true }, sessionId)).result?.result?.value;
    for (let i = 0; i < 20 && !(await ev(`!!document.querySelector('omnibox-input')?.shadowRoot?.querySelector('#input-text')`)); i++) await sleep(250);
    await ev(`document.querySelector('omnibox-input').shadowRoot.querySelector('#input-text').focus()`);
    await send("Input.insertText", { text }, sessionId);
    await sleep(4000);
    const rows = await ev(`(() => {
      const all = (root, sel, out = []) => {
        root.querySelectorAll(sel).forEach((e) => out.push(e));
        root.querySelectorAll('*').forEach((e) => e.shadowRoot && all(e.shadowRoot, sel, out));
        return out;
      };
      const table = all(document, 'output-results-group')[0];
      if (!table) return null;
      return all(table.shadowRoot ?? table, 'tr').map((tr) =>
        all(tr.shadowRoot ?? tr, 'td, output-match, a').map((c) => (c.innerText ?? c.textContent ?? '') + ' ' + (c.href ?? '')).join(' | '));
    })()`);
    await send("Target.closeTarget", { targetId });
    if (!rows) throw new Error("chrome://omnibox showed no results table");
    return rows.filter((r) => r.includes("search-calculator-answer"));
  };

  const sum = await calculatorRows("2+2*3");
  check(sum.length > 0, "2+2*3 gets a calculator answer");
  check(sum.some((r) => r.includes("2+2*3 = 8")), "the answer reads 2+2*3 = 8");
  check(sum.some((r) => /duckduckgo\.com\/\?q=2%2B2\*3/.test(r)), "choosing it searches for the expression, not an empty query");
  check((await calculatorRows("2024-01-05")).length === 0, "a date gets no calculator answer");
  check((await calculatorRows("42")).length === 0, "a bare number gets no calculator answer");
  ws.close();
} catch (e) {
  check(false, String(e));
} finally {
  browser.kill();
  await sleep(1000);
  rmSync(profile, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
