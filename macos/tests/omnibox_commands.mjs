// Checks the address bar's browser commands in a packaged Tantalum. It
// launches the app headless on a throwaway profile, types into chrome://omnibox
// (Chromium's autocomplete debug page) and asserts on the final result.
// Running a chosen command needs the real address bar, so that part is a
// hand check.
//
//   node macos/tests/omnibox_commands.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const port = 9300 + Math.floor(Math.random() * 600);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = mkdtempSync(join(tmpdir(), "tantalum-cmd-"));
// Debug pages are off by default; only this throwaway profile turns them on.
writeFileSync(join(profile, "Local State"), JSON.stringify({ internal_only_uis_enabled: true }));
// A container list with Work renamed, Personal and Shopping gone and one
// added: the container commands must follow it.
mkdirSync(join(profile, "Default"));
writeFileSync(join(profile, "Default", "Preferences"), JSON.stringify({
  tantalum: { containers: [
    { key: "work", name: "Office", colour: 1 },
    { key: "banking", name: "", colour: 2 },
    { key: "ctravel", name: "Travel", colour: 5 },
  ] },
}));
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

  // The rows of the combined result for `text`, in order: each row is the
  // cell texts of one <tr> in the first output table (the final result).
  const resultRows = async (text) => {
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
    // Drop blank rows and the column header, whose cells link to each column's
    // source (page_transition_types.h among them), so rows[0] is the first result.
    return rows.filter((r) => r.trim() !== "" && !r.includes("page_transition_types.h"));
  };
  const command = (id) => (r) => r.includes(`tantalum-command/${id}`);
  const anyCommand = (r) => r.includes("tantalum-command/");
  // Commands enabled in this headless window. Print is not, since headless
  // has no printing, and a disabled command is never offered.
  const CLEAN_UP = 34070, SLEEP = 34090, SAVE_PAGE = 35004;

  let rows = await resultRows(">clean");
  check(rows.some(command(CLEAN_UP)), "typing >clean offers Clean Up Tabs");
  check(rows.length > 0 && command(CLEAN_UP)(rows[0]), "after >, the command comes first and takes Return");
  rows = await resultRows("clean up tabs");
  check(rows.some(command(CLEAN_UP)), "typing clean up tabs also offers Clean Up Tabs");
  check(rows.length > 0 && !anyCommand(rows[0]), "without >, a command never takes Return from the search");
  rows = await resultRows(">sle ta");
  check(rows.some(command(SLEEP)), "each typed word matches the start of a word (>sle ta finds Sleep Tab)");
  rows = await resultRows(">save page");
  check(rows.some((r) => command(SAVE_PAGE)(r) && /Save Page As/.test(r) && !/Save Page As(\.\.\.|\u2026)/.test(r)),
    "labels drop the menu's ellipsis (>save page shows Save Page As)");
  check(!(await resultRows("ti")).some(anyCommand), "two letters without > offer no command");
  check(!(await resultRows(">zzqx")).some(anyCommand), "a name no command has offers none");
  check(!(await resultRows(">apple events")).some(anyCommand), "Allow JavaScript from Apple Events is not offered");
  // The commands zip-more-commands-into-the-menus.patch adds: each is
  // offered only while its menu item exists, is enabled, and its browser
  // action is built (yoke-commands-to-browser-actions.patch).
  for (const [typed, id, name] of [
    [">tidy pinned", 34091, "Tidy Pinned Tabs"],
    [">clear recently", 34092, "Clear Recently Closed"],
    [">other side", 34093, "Go to Other Side of Split"],
    [">swap sides", 34094, "Swap Sides of Split"],
    [">copy visible", 34095, "Copy Visible Page as Image"],
    [">capture area", 35031, "Capture Area"],
    [">copy diag", 34096, "Copy Diagnostics"],
    [">report a", 34097, "Report a Problem"],
    [">rename tab", 34118, "Rename Tab"],
    [">split below", 34120, "Add Tab to New Split Below"],
    [">darken this", 34098, "Darken This Site"],
    [">next profile", 34123, "Next Profile"],
    [">close all", 34125, "Close All Tabs"],
    [">undo clear", 34126, "Undo Clear Tabs"],
    [">reopen closed window", 34127, "Reopen Closed Window"],
    [">copy whole", 34128, "Copy Whole Page as Image"],
    [">keyboard short", 34129, "Keyboard Shortcuts"],
    [">change tab icon", 34130, "Change Tab Icon"],
    [">fold pinned", 34131, "Fold Pinned Tabs"],
    [">find and rep", 34132, "Find and Replace"],
    [">copy freeze", 34133, "Copy Freeze Report"],
    [">set up tant", 34134, "Set Up Tantalum"],
    [">tour of the", 34135, "Tour of the Window"],
    [">new tab gro", 34101, "New Tab Group"],
    // File > New Container Tab: one command per container on the list,
    // in order, by its name.
    [">new office", 34110, "New Office Tab"],
    [">new banking", 34111, "New Banking Tab"],
    [">new travel", 34112, "New Travel Tab"],
  ]) {
    rows = await resultRows(typed);
    check(rows.some((r) => command(id)(r) && r.includes(name)), `typing ${typed} offers ${name}`);
  }
  const containerCommand = (r) => /tantalum-command\/3411[0-7]\b/.test(r);
  for (const typed of [">new personal", ">new work tab", ">new shopping"]) {
    check(!(await resultRows(typed)).some(containerCommand), `typing ${typed} offers no container the list doesn't have`);
  }
  ws.close();
} catch (e) {
  check(false, String(e));
} finally {
  browser.kill();
  await sleep(1000);
  rmSync(profile, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
