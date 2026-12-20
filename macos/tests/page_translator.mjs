// Checks Tantalum's Translate Page scripts: the exact strings in
// patches/macos/trivalent/wire-translate-menus-to-on-device-translation.patch,
// run in a packaged Tantalum, headless, in an isolated world of a real page,
// as the browser runs them. A stand-in "translation" upper-cases the text,
// so the check needs no language pack:
//
// * collect returns the page's visible text, trimmed, and skips code, form
//   fields, editable areas, translate="no", class "notranslate", scripts,
//   styles and text without letters;
// * the page's own scripts cannot see what collect keeps;
// * apply writes each translation back with the node's original leading and
//   trailing whitespace, leaves a node alone when its translation is null,
//   and leaves a node the page changed after collect showing the page's text;
// * restore puts the original text back, except where the page has since
//   changed a node.
//
//   node macos/tests/page_translator.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const patch = readFileSync(
  new URL("../../patches/macos/trivalent/wire-translate-menus-to-on-device-translation.patch", import.meta.url),
  "utf8",
);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (ok, what, detail) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`);
  if (!ok) failures++;
};

// The scripts header as the patch adds it, minus the diff's "+" prefixes.
const header = patch
  .split("\n+++ b/chrome/browser/on_device_translation/tantalum_page_translator_scripts.h\n")[1]
  .split("\ndiff --git ")[0]
  .split("\n")
  .filter((l) => l.startsWith("+"))
  .map((l) => l.slice(1))
  .join("\n");
const constant = (name) => {
  const m = header.match(new RegExp(`${name}\\[\\] = (?:R"JS\\(([\\s\\S]*?)\\)JS"|"([^"]*)");`));
  if (!m) throw new Error(`${name} is not in the patch`);
  return m[1] ?? m[2];
};
const collect = constant("kTantalumCollectScript");
const apply = (out) => constant("kTantalumApplyScriptStart") + JSON.stringify(out) + constant("kTantalumApplyScriptEnd");
const restore = constant("kTantalumRestoreScript");

const page = `<!doctype html><title>t</title><body>
<p id="a">  Hello world  </p>
<p id="b">One <b id="b2">bold</b> word</p>
<p id="n">12 345</p>
<pre id="pre">keep this</pre><code id="code">keep code</code>
<textarea id="ta">keep field</textarea>
<div id="ce" contenteditable>keep edit</div>
<div id="no" translate="no">keep no</div>
<div class="notranslate"><span id="nt">keep notranslate</span></div>
<p id="later">Page text</p>
<script>var x = "keep script";</script><style>p{}</style>
</body>`;
const server = createServer((req, res) => {
  res.setHeader("content-type", "text/html");
  res.end(page);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}/`;

const port = 9300 + Math.floor(Math.random() * 600);
const profile = mkdtempSync(join(tmpdir(), "tantalum-translate-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
const browser = spawn(join(app, "Contents/MacOS/Tantalum Browser"), [
  "--headless=new",
  // Keep the login keychain out of it: with HOME elsewhere, macOS
  // can't find it and offers to reset the user's keychain.
  "--use-mock-keychain",
  `--user-data-dir=${profile}`,
  `--remote-debugging-port=${port}`,
  url,
], { stdio: "ignore", env: { ...process.env, HOME: home } });
try {
  let target;
  for (let i = 0; i < 60 && !target; i++) {
    await sleep(500);
    const list = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json(), () => []);
    target = list.find((t) => t.type === "page" && t.url === url);
  }
  if (!target) throw new Error("the page never opened");
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener("open", r));
  let id = 0;
  const pending = new Map();
  ws.addEventListener("message", (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
  });
  const send = (method, params = {}) => new Promise((r) => {
    const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params }));
  });
  const value = async (expression, contextId) => {
    const r = await send("Runtime.evaluate", { expression, contextId, returnByValue: true });
    if (r.error || r.result.exceptionDetails) throw new Error(JSON.stringify(r.error ?? r.result.exceptionDetails));
    return r.result.result.value;
  };
  const main = (expression) => value(expression);
  const text = (id) => main(`document.getElementById(${JSON.stringify(id)}).firstChild.nodeValue`);

  for (let i = 0; i < 20 && (await main("document.readyState")) !== "complete"; i++) await sleep(250);
  const { result: { frameTree } } = await send("Page.getFrameTree");
  const world = await send("Page.createIsolatedWorld", { frameId: frameTree.frame.id, worldName: "tantalum-test" });
  const isolated = (expression) => value(expression, world.result.executionContextId);

  const texts = await isolated(collect);
  check(
    JSON.stringify(texts) === JSON.stringify(["Hello world", "One", "bold", "word", "Page text"]),
    "collect returns the visible text, trimmed, and skips the rest",
    texts,
  );
  check((await main("typeof globalThis.tantalumTranslate")) === "undefined", "the page cannot see the collected nodes");

  // The page changes one node between collect and apply.
  await main(`document.getElementById("later").firstChild.nodeValue = "Changed by the page"`);
  const out = texts.map((t) => (t === "word" ? null : t.toUpperCase()));
  const changed = await isolated(apply(out));
  check(changed === texts.length - 2, "apply changes every node but the null one and the one the page changed", changed);
  check((await text("a")) === "  HELLO WORLD  ", "a translated node keeps its whitespace", await text("a"));
  check((await main(`document.getElementById("b").textContent`)) === "ONE BOLD word", "a null translation leaves the node alone", await main(`document.getElementById("b").textContent`));
  check((await text("later")) === "Changed by the page", "a node the page changed keeps the page's text", await text("later"));
  const kept = { n: "12 345", pre: "keep this", code: "keep code", ce: "keep edit", no: "keep no", nt: "keep notranslate" };
  for (const [keep, original] of Object.entries(kept)) {
    check((await text(keep)) === original, `skipped #${keep} is unchanged`, await text(keep));
  }
  check((await main(`document.getElementById("ta").value`)) === "keep field", "the form field is unchanged");

  // The page changes a translated node; restore leaves that one alone.
  await main(`document.getElementById("b2").firstChild.nodeValue = "page bold"`);
  const restored = await isolated(restore);
  check(restored === texts.length - 3, "restore puts back every translated node the page left alone", restored);
  check((await text("a")) === "  Hello world  ", "restore brings back the original text", await text("a"));
  check((await text("b2")) === "page bold", "restore keeps the page's later change", await text("b2"));
  check((await isolated(apply(out))) === 0, "after restore, apply has nothing to write to");
  ws.close();
} catch (e) {
  check(false, String(e));
} finally {
  browser.kill();
  server.close();
  await sleep(500);
  rmSync(profile, { recursive: true, force: true });
  rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
