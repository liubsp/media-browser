// Drives an installed Chrome or Chromium without a window, over its debugging protocol. No packages needed.
// Set CHROME to the program's path if it isn't found by itself.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { delimiter, join } from "node:path";
import { setTimeout } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const PROGRAMS = [
  process.env.CHROME,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/usr/bin/google-chrome",
  "/usr/bin/google-chrome-stable",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
];

const KEYS = {
  ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Enter: 13, Escape: 27, Tab: 9, " ": 32,
};

export const sleep = (ms) => setTimeout(ms);

/** The environment of the browser. Before Chrome on Linux opens a player's link it asks, and until somebody answers, no key
 *  or touch reaches the page. It neither asks nor opens anything where `xdg-settings` says that such links are its own. */
function environment(folder) {
  if (process.platform !== "linux") return process.env;
  writeFileSync(join(folder, "xdg-settings"), "#!/bin/sh\necho yes\n", { mode: 0o755 });
  return { ...process.env, PATH: `${folder}${delimiter}${process.env.PATH}` };
}

/** Starts the browser with a profile of its own, which `close` deletes again. With `memory` it keeps the pages one
 *  leaves, as phones and computers do, and shows them again as they were; an Android WebView loads them again. */
export async function launch({ memory = false } = {}) {
  const program = PROGRAMS.find((path) => path && existsSync(path));
  if (!program) throw new Error("No Chrome or Chromium found; set CHROME to its path");
  const scratch = fileURLToPath(new URL("../../../../.tmp/", import.meta.url));
  mkdirSync(scratch, { recursive: true });
  const profile = mkdtempSync(join(scratch, "chrome-"));
  const child = spawn(program, [
    "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
    "--no-default-browser-check", "--disable-extensions", "--disable-background-networking", "--disable-sync",
    "--mute-audio", "--hide-scrollbars", "--use-mock-keychain",
    // Otherwise the page follows this machine's own setting, and with reduced motion nothing glides.
    "--force-prefers-no-reduced-motion",
    // Otherwise a machine without a mouse, such as a server, would count as a device with keys only. (Hover: 2; fine: 4.)
    "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4",
    `--disable-features=${memory ? "" : "BackForwardCache,"}Translate,MediaRouter`,
    "about:blank",
  ], { stdio: ["ignore", "ignore", "pipe"], env: environment(profile) });
  const stop = () => child.kill("SIGKILL");
  process.once("exit", stop);

  const address = await new Promise((found, failed) => {
    let text = "";
    child.stderr.on("data", (part) => {
      text += part;
      const match = text.match(/DevTools listening on (ws:\S+)/);
      if (match) found(match[1]);
    });
    child.once("error", failed);
    child.once("exit", () => failed(new Error(`The browser stopped at once:\n${text}`)));
  });

  const socket = new WebSocket(address);
  await new Promise((open, failed) => {
    socket.onopen = open;
    socket.onerror = failed;
  });
  let count = 0;
  const waiting = new Map();
  const listeners = new Set();
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (!message.id) return listeners.forEach((listener) => listener(message));
    const { done, failed } = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.error) failed(new Error(message.error.message));
    else done(message.result);
  };
  const send = (method, params = {}, sessionId) => new Promise((done, failed) => {
    waiting.set(++count, { done, failed });
    socket.send(JSON.stringify({ id: count, method, params, sessionId }));
  });

  return {
    page: (screen) => openPage(send, listeners, screen),
    async close() {
      const gone = new Promise((done) => child.once("exit", done));
      await send("Browser.close").catch(() => {});
      await Promise.race([gone, setTimeout(3000, null, { ref: false })]);
      stop();
      child.stderr.destroy(); // the browser's crash handler lives on and holds the other end
      process.off("exit", stop);
      rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    },
  };
}

// Whether a page brought back from memory has drawn. Seen in 3 of 90 runs, each time right after the browser had started:
// OK on a link, 2 to 3 ms after the page was back, reached the link and still opened nothing. The cause isn't known.
// Since the tests wait for two pictures first: 0 of 270.
const NOTE_BACK = `addEventListener("pageshow", ({ persisted }) => {
  if (!persisted) return;
  window.comingBack = true;
  requestAnimationFrame(() => requestAnimationFrame(() => { window.comingBack = false; }));
})`;

// Whether the page is about to be left. A tablet's first page loads itself again at once, and counts as complete until the
// next one takes its place, which for a moment has no elements at all.
const NOTE_LEAVING = `navigation.addEventListener("navigate", () => { window.leaving = true; })`;

/** A new tab, apart from the others' storage. `screen`: width, height, and optionally scale, touch and the user agent. */
async function openPage(send, listeners, { width, height, scale = 1, touch = false, agent }) {
  const { browserContextId } = await send("Target.createBrowserContext");
  const { targetId } = await send("Target.createTarget", { url: "about:blank", browserContextId });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const call = (method, params) => send(method, params, sessionId);
  const errors = [];
  const opened = []; // where scripts led the page, players' links included, which open nothing here
  let slow = 0;
  let screens = null;
  const listener = async ({ sessionId: of, method, params }) => {
    if (of !== sessionId) return;
    if (method === "Runtime.exceptionThrown") {
      const { exceptionDetails: thrown } = params;
      const error = thrown.exception?.description ?? thrown.text;
      // On a slow machine Chrome may draw a page before it has the picture of the last one. It then goes without the view
      // transition, and says so where no script can catch it.
      if (!error.includes("Page already revealed")) errors.push(error);
    } else if (method === "Page.frameRequestedNavigation") {
      opened.push(params.url);
    } else if (method === "Page.screencastFrame") {
      screens?.push(params.data);
      await call("Page.screencastFrameAck", { sessionId: params.sessionId }).catch(() => {});
    } else if (method === "Fetch.requestPaused") {
      await setTimeout(slow, null, { ref: false });
      const { requestId, responseStatusCode: responseCode, responseHeaders = [] } = params;
      const kept = responseHeaders.filter(({ name }) => name.toLowerCase() !== "cache-control");
      const go = responseCode ? ["Fetch.continueResponse", { requestId, responseCode, responseHeaders: kept }]
        : ["Fetch.continueRequest", { requestId }];
      await call(...go).catch(() => {}); // the page is gone
    }
  };
  listeners.add(listener);
  await call("Page.enable");
  await call("Runtime.enable");
  await call("Page.addScriptToEvaluateOnNewDocument", { source: NOTE_BACK });
  await call("Page.addScriptToEvaluateOnNewDocument", { source: NOTE_LEAVING });
  await call("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile: touch });
  await call("Emulation.setTouchEmulationEnabled", { enabled: touch, maxTouchPoints: touch ? 5 : 1 });
  await call("Emulation.setFocusEmulationEnabled", { enabled: true });
  if (agent) await call("Emulation.setUserAgentOverride", { userAgent: agent });

  const page = {
    call,
    errors,
    opened,

    /** The value of an expression in the page; promises are awaited. */
    async run(expression) {
      const asked = call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
      asked.catch(() => {}); // it may still fail after the wait below
      const late = new AbortController();
      const answer = await Promise.race([asked, setTimeout(60000, null, { signal: late.signal }).catch(() => null)])
        .finally(() => late.abort());
      if (!answer) throw new Error(`No answer from the page: ${expression}`);
      if (answer.exceptionDetails) throw new Error(answer.exceptionDetails.exception?.description);
      return answer.result.value;
    },

    /** Waits until the expression holds; one that throws, as between two pages, counts as not yet. */
    async until(expression, wait = 20000) {
      const end = Date.now() + wait;
      while (!(await page.run(`!window.comingBack && (${expression})`).catch(() => false))) {
        if (Date.now() > end) throw new Error(`Never came true: ${expression}`);
        await sleep(25);
      }
    },

    /** From now on the scripts that work on a drawn page arrive this much later. */
    async delayScript(ms) {
      slow = ms;
      await call("Network.setCacheDisabled", { cacheDisabled: true });
      await call("Fetch.enable", { patterns: ["focus", "library", "question"].map((name) => ({ urlPattern: `*/${name}.js*` })) });
    },

    /** Has the browser keep the question before deleting in memory too, as Safari may: Chrome loads it anew, since the
     *  program says `no-store`. */
    async keepQuestions() {
      await call("Fetch.enable", { patterns: [{ urlPattern: "*/delete*", requestStage: "Response" }] });
    },

    async open(url) {
      await call("Page.navigate", { url });
      await page.until(`!window.leaving && location.href === ${JSON.stringify(url)} && document.readyState === "complete"`);
    },

    /** Loads the page again; the old one stays there, complete, until the new one takes its place. */
    async reload() {
      await page.run("window.leaving = true");
      await call("Page.reload");
      await page.until(`!window.leaving && document.readyState === "complete"`);
    },

    async key(key, { repeat = false, release = true } = {}) {
      const event = { key, code: key, windowsVirtualKeyCode: KEYS[key] };
      const text = { Enter: "\r", " ": " " }[key];
      await call("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", autoRepeat: repeat, text, ...event });
      if (release) await call("Input.dispatchKeyEvent", { type: "keyUp", ...event });
    },

    async keys(...keys) {
      for (const key of keys) await page.key(key);
    },

    touch: (x, y) => call("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] }),
    letGo: () => call("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }),

    async tap(x, y) {
      await page.touch(x, y);
      await page.letGo();
    },

    /** Draws a finger from here to the left. (`Input.synthesizeScrollGesture` never moves the finger on Linux.) */
    async swipeLeft(x, y, by) {
      await page.touch(x, y);
      for (let gone = 10; gone <= by; gone += 10) {
        await call("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x - gone, y }] });
      }
      await page.letGo();
    },

    async click(x, y) {
      const at = { x, y, button: "left", clickCount: 1 };
      await call("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await call("Input.dispatchMouseEvent", { type: "mousePressed", ...at });
      await call("Input.dispatchMouseEvent", { type: "mouseReleased", ...at });
    },

    async picture() {
      const { data } = await call("Page.captureScreenshot", { format: "png" });
      return Buffer.from(data, "base64");
    },

    /** Everything that is on the screen one after the other while the steps go on, each as a small JPEG in base64. */
    async film(steps) {
      screens = [];
      await call("Page.startScreencast", { format: "jpeg", quality: 80, maxWidth: 480, maxHeight: 480 });
      await steps();
      await call("Page.stopScreencast");
      const seen = screens;
      screens = null;
      return seen;
    },

    /** Waits until nothing scrolls any more. */
    async still() {
      await page.run(`new Promise((done) => {
        const where = () => [scrollY, ...[...document.querySelectorAll("[data-track]")].map((e) => e.scrollLeft)].join();
        let last = where(), same = 0;
        const look = () => {
          const now = where();
          same = now === last ? same + 1 : 0;
          last = now;
          same > 8 ? done() : requestAnimationFrame(look);
        };
        requestAnimationFrame(look);
      })`);
    },

    async close() {
      listeners.delete(listener);
      await send("Target.disposeBrowserContext", { browserContextId });
    },
  };
  return page;
}
