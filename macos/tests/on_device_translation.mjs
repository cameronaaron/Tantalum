// Checks the TantalumOnDeviceTranslation switch end to end in a packaged
// Tantalum, headless, on a throwaway profile and home folder. It downloads
// Google's TranslateKit engine and a French-to-English pack through
// GrapheneOS's Vanadium proxy, so it needs the network and takes a few minutes.
//
// 1. Switch off: websites cannot use the Translator API, and nothing is
//    downloaded for them.
// 2. Switch on: the test page is allowed the API through the profile's
//    preferences, since Tantalum's own command can't be pressed headless.
//    French comes back in English, the engine and pack are on disk, the
//    translation process runs sandboxed with no network, and the only Google
//    host request is for Widevine, so downloads went through the proxy.
// 3. Switch off again, same profile: the engine, the pack and their prefs
//    are gone after the start.
// 4. Switch on again, same profile: translation works again, and the engine
//    and pack are downloaded afresh, only through the proxy.
//
//   node macos/tests/on_device_translation.mjs ["work/test-dist/Tantalum Test.app"]
//
// Exits non-zero on any failure. Needs Node 22 or later (global WebSocket).
import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { testApp } from "./test_app.mjs";

const app = testApp(process.argv[2]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0;
const check = (ok, what, detail) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok || detail === undefined ? "" : `: ${JSON.stringify(detail)}`}`);
  if (!ok) failures++;
};

const server = createServer((req, res) => {
  res.setHeader("content-type", "text/html");
  res.end(`<!doctype html><html lang="fr"><title>t</title><p>Bonjour le monde</p>`);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}/`;
const WIDEVINE = "oimompecagnajdejgnnjijobebaeigek";

const profile = mkdtempSync(join(tmpdir(), "tantalum-odt-"));
const home = mkdtempSync(join(tmpdir(), "tantalum-home-"));
const translateKit = join(profile, "TranslateKit");

async function withBrowser(args, body) {
  const port = 9300 + Math.floor(Math.random() * 600);
  const browser = spawn(join(app, "Contents/MacOS/Tantalum Browser"), [
    "--headless=new",
    // Keep the login keychain out of it: with HOME elsewhere, macOS
    // can't find it and offers to reset the user's keychain.
    "--use-mock-keychain",
    `--user-data-dir=${profile}`,
    `--remote-debugging-port=${port}`,
    ...args,
    url,
  ], { stdio: "ignore", env: { ...process.env, HOME: home } });
  let ws;
  try {
    let target;
    for (let i = 0; i < 60 && !target; i++) {
      await sleep(500);
      const list = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json(), () => []);
      target = list.find((t) => t.type === "page" && t.url === url);
    }
    if (!target) throw new Error("the page never opened");
    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((r) => ws.addEventListener("open", r));
    let id = 0;
    const pending = new Map();
    ws.addEventListener("message", (m) => {
      const msg = JSON.parse(m.data);
      if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    });
    const evaluate = (expression) => new Promise((r) => {
      const i = ++id;
      pending.set(i, (msg) => r(msg.result?.exceptionDetails ? { error: msg.result.exceptionDetails.exception?.description } : { value: msg.result?.result?.value }));
      ws.send(JSON.stringify({ id: i, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true, userGesture: true } }));
    });
    await body(evaluate, browser.pid);
    // Quit cleanly so the NetLog is complete.
    const version = await fetch(`http://127.0.0.1:${port}/json/version`).then((r) => r.json());
    const bws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((r) => bws.addEventListener("open", r));
    bws.send(JSON.stringify({ id: 1, method: "Browser.close" }));
    for (let i = 0; i < 40 && browser.exitCode === null; i++) await sleep(250);
  } finally {
    ws?.close();
    if (browser.exitCode === null) browser.kill();
    await sleep(500);
  }
}

const translate = `(async () => {
  const t = await Translator.create({ sourceLanguage: "fr", targetLanguage: "en" });
  return await t.translate("Bonjour le monde");
})()`;

// The child processes of `pid` whose command line names the translation
// sandbox.
function translationProcesses(pid) {
  const ps = execFileSync("ps", ["-Ao", "pid=,ppid=,command="], { encoding: "utf8" });
  const rows = ps.trim().split("\n").map((l) => l.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)).filter(Boolean);
  const mine = new Set([String(pid)]);
  for (let grew = true; grew;) {
    grew = false;
    for (const [, p, pp] of rows) if (mine.has(pp) && !mine.has(p)) { mine.add(p); grew = true; }
  }
  return rows.filter(([, p, , cmd]) => mine.has(p) && cmd.includes("--service-sandbox-type=on_device_translation")).map(([, p]) => p);
}

// Turns the switch on for one start of the browser and checks translation
// works, runs sandboxed without network, and downloads only through the
// proxy. `round` names the netlog, so each start is checked on its own.
async function switchedOn(round) {
  const prefs = join(profile, "Default", "Preferences");
  const p = JSON.parse(readFileSync(prefs, "utf8"));
  p.on_device_translation = { ...(p.on_device_translation ?? {}), translator_api_allowed: true };
  writeFileSync(prefs, JSON.stringify(p));
  const netlog = join(profile, `netlog-${round}.json`);
  await withBrowser(["--enable-features=TantalumOnDeviceTranslation", `--log-net-log=${netlog}`], async (evaluate, pid) => {
    const r = await evaluate(translate);
    check(typeof r.value === "string" && /hello/i.test(r.value) && /world/i.test(r.value), `${round} time on: French comes back in English`, r);
    const procs = translationProcesses(pid);
    check(procs.length > 0, `${round} time on: translation runs in a process with the on_device_translation sandbox`, procs);
    for (const proc of procs) {
      let lsof = "";
      try {
        lsof = execFileSync("lsof", ["-a", "-i", "-n", "-P", "-p", proc], { encoding: "utf8" });
      } catch (e) {
        lsof = e.stdout ?? ""; // lsof exits 1 when it finds nothing
      }
      check(lsof.trim() === "", `${round} time on: the translation process ${proc} has no network connections`, lsof);
    }
  });
  check(existsSync(join(translateKit, "lib")) && existsSync(join(translateKit, "models")), `${round} time on: the engine and the pack are on disk`);
  const log = readFileSync(netlog, "utf8");
  const urls = [...new Set([...log.matchAll(/"(?:url|original_url)":"(https?:[^"]+)"/g)].map((m) => m[1]))];
  const google = urls.filter((u) => /^https?:\/\/[^/]*(google|gvt1|gstatic|googleapis)\.(com|net)\//.test(u) && !u.includes(WIDEVINE));
  check(google.length === 0, `${round} time on: no Google request fetches anything but Widevine`, google);
  check(urls.some((u) => u.startsWith("https://dl.vanadium.app/")), `${round} time on: the downloads came from dl.vanadium.app`, urls.filter((u) => u.includes("vanadium")));
}

try {
  // 1. Off: websites get nothing.
  await withBrowser(["--disable-features=TantalumOnDeviceTranslation"], async (evaluate) => {
    const r = await evaluate(translate);
    check(r.error !== undefined, "with the switch off, a website cannot use the Translator API", r);
  });
  check(!existsSync(translateKit), "with the switch off, nothing is downloaded");
  // On is the default: no flag.
  await withBrowser([], async (evaluate) => {
    const r = await evaluate(translate);
    check(r.error !== undefined, "with the switch on, a website still cannot use the Translator API", r);
  });
  // On is the default, so this is what a new profile does on its own.
  check(!existsSync(translateKit), "with the switch on, nothing downloads until a page is translated");

  // 2. On.
  await switchedOn("first");

  // 3. Off again: deleted.
  // Quit as soon as the browser is up. The delete must not rely on the browser
  // staying open long enough for an idle-time task.
  await withBrowser(["--disable-features=TantalumOnDeviceTranslation"], async () => {});
  check(!existsSync(join(translateKit, "lib")) && !existsSync(join(translateKit, "models")), "turning the switch off deletes the engine and the pack");
  const state = JSON.parse(readFileSync(join(profile, "Local State"), "utf8"));
  // Every TranslateKit pref, the engine's and each pack's path and
  // registered flag, is back to its empty default.
  const set = [];
  const walk = (v, path) => {
    if (v && typeof v === "object") for (const [k, w] of Object.entries(v)) walk(w, `${path}.${k}`);
    else if (v === true || (typeof v === "string" && v !== "")) set.push(path);
  };
  walk(state.on_device_translation ?? {}, "on_device_translation");
  check(set.length === 0, "turning the switch off clears TranslateKit's prefs", set);

  // 4. On again: everything comes back, fetched afresh.
  await switchedOn("second");
} catch (e) {
  check(false, String(e));
} finally {
  server.close();
  rmSync(profile, { recursive: true, force: true });
  rmSync(home, { recursive: true, force: true });
}
process.exit(failures ? 1 : 0);
