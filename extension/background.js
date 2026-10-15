// Kudu's browser extension: tells the Kudu daemon on this computer which tab is in front.
//
// - Event-driven: it wakes on a tab switch, a URL or title change of the active tab, or a
//   window focus change, sends one message if something changed, and sleeps again. It never
//   polls; the daemon extends the last tab it heard of with its own 1 s tick while the browser
//   is in front.
// - Each message goes through the native-messaging host (the `kudu` binary, started by the
//   browser for that one message), which relays it to the daemon's local socket. Nothing stays
//   connected, so the service worker can sleep.
// - When the daemon is off, it backs off quietly: it skips sending for a while after each
//   failure (doubling, up to a minute), then tries again on the next event. No timers, no
//   retries of its own, nothing in the console.
//
// What it sends is decided in privacy.js. See docs/BROWSER_EXTENSION.md.

import { NATIVE_HOST } from "./brand.js";
import { report } from "./privacy.js";

const BACKOFF_FIRST_MS = 5_000;
const BACKOFF_MAX_MS = 60_000;

// The worker loses its memory whenever it sleeps. What must outlive that is kept in the
// extension's own IndexedDB (chrome.storage would need another permission): never a page's
// address or title, only these.
const DEFAULTS = {
  session: null, // a random id: the daemon orders messages within it
  seq: 0, // the last message's number in this session
  rules: null, // the exclusion rules, from the daemon
  rulesVersion: null,
  failures: 0,
  retryAt: 0,
  attempts: 0, // messages tried (the tests read it: no retry storm)
  delivered: 0,
};

// The last report the daemon took, to send only changes. In memory only: it holds the tab's
// address and title. After the worker sleeps, the next event sends the tab again.
let last = null;

function db() {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open("extension-state", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("state");
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
}

async function load() {
  const d = await db();
  const value = await new Promise((resolve, reject) => {
    const req = d.transaction("state").objectStore("state").get("state");
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  d.close();
  return { ...DEFAULTS, ...(value || {}) };
}

async function save(s) {
  const d = await db();
  await new Promise((resolve, reject) => {
    const tx = d.transaction("state", "readwrite");
    tx.objectStore("state").put(s, "state");
    tx.oncomplete = resolve;
    tx.onerror = () => reject(tx.error);
  });
  d.close();
}

async function ask(message) {
  try {
    const reply = await chrome.runtime.sendNativeMessage(NATIVE_HOST, message);
    return reply && typeof reply === "object" ? reply : { ok: false };
  } catch {
    // No host registered, or it failed: the same as a daemon that is off.
    return { ok: false };
  }
}

async function frontTab() {
  try {
    const win = await chrome.windows.getLastFocused({ windowTypes: ["normal", "popup"] });
    if (!win || win.id === undefined) {
      return null;
    }
    const [tab] = await chrome.tabs.query({ active: true, windowId: win.id });
    return tab || null;
  } catch {
    return null;
  }
}

async function fail(s) {
  s.failures += 1;
  s.retryAt = Date.now() + Math.min(BACKOFF_FIRST_MS * 2 ** (s.failures - 1), BACKOFF_MAX_MS);
  // Whatever the daemon had may be gone with it: say it again once it's back.
  last = null;
  await save(s);
}

async function sync(reason) {
  const s = await load();
  if (!s.session) {
    s.session = crypto.randomUUID();
  }
  if (Date.now() < s.retryAt) {
    return;
  }
  if (!s.rules) {
    s.attempts += 1;
    const r = await ask({ type: "rules" });
    if (!r.ok || !Array.isArray(r.rules)) {
      return fail(s);
    }
    s.rules = r.rules;
    s.rulesVersion = r.version || null;
  }
  let message;
  if (reason === "blur") {
    // No browser window in front, or one this extension may not see (an incognito window it
    // isn't allowed in): the daemon must not go on with the last tab.
    message = { type: "none" };
  } else {
    const tab = await frontTab();
    message = tab ? { type: "tab", ...report(tab, s.rules) } : { type: "none" };
  }
  const key = JSON.stringify(message);
  if (key === last && reason !== "focus") {
    await save(s);
    return;
  }
  s.seq += 1;
  s.attempts += 1;
  const r = await ask({ ...message, session: s.session, seq: s.seq });
  if (!r.ok) {
    return fail(s);
  }
  s.failures = 0;
  s.retryAt = 0;
  last = key;
  s.delivered += 1;
  if (r.rules_version && r.rules_version !== s.rulesVersion) {
    // The user's exclusions changed: fetch them before the next message.
    s.rules = null;
  }
  await save(s);
}

// One at a time, in the order the events came.
let queue = Promise.resolve();
function schedule(reason) {
  queue = queue.then(() => sync(reason)).catch(() => {});
}

chrome.tabs.onActivated.addListener(() => schedule("tab"));
chrome.tabs.onUpdated.addListener((_id, change, tab) => {
  // Only the active tab's address or title; not its loading state, favicon or audio.
  if (tab.active && (change.url !== undefined || change.title !== undefined)) {
    schedule("tab");
  }
});
chrome.windows.onFocusChanged.addListener((id) =>
  schedule(id === chrome.windows.WINDOW_ID_NONE ? "blur" : "focus"),
);
chrome.runtime.onStartup.addListener(() => schedule("focus"));
chrome.runtime.onInstalled.addListener(() => schedule("focus"));
