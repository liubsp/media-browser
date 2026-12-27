// What the tests share: the screens, and for each test a page, the real program and a stand-in for its server.

import assert from "node:assert/strict";
import { launch } from "./browser.mjs";
import { serve } from "./pages.mjs";

const ANDROID = "Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

export const TV = { width: 960, height: 540, scale: 2, agent: `${ANDROID} MediaBrowserApp/0.1.6` }; // what a TV with 1080 lines gives a WebView
export const PHONE = { width: 390, height: 844, scale: 2, touch: true, agent: ANDROID };
export const SMALL_PHONE = { width: 360, height: 640, touch: true, agent: ANDROID };
export const PHONE_ON_ITS_SIDE = { width: 844, height: 390, touch: true, agent: ANDROID };
export const TABLET = { width: 820, height: 1180, touch: true, agent: MAC }; // an iPad says it is a Mac
export const COMPUTER = { width: 1440, height: 900, agent: MAC };
export const SCREENS = [{ ...TV, width: 1920, height: 1080, scale: 1 }, { ...TV, width: 1280, height: 720, scale: 1 }, TV, TABLET,
  { ...TABLET, width: 1180, height: 820 }, PHONE, PHONE_ON_ITS_SIDE, SMALL_PHONE, COMPUTER, { ...COMPUTER, width: 2560, height: 1440 }];

// What was played on the device before; Home then begins with these, and the series with the fifth episode of season 2.
export const PLAYED = ["0", "1", "2", "3", "4", "5", "6", "7", "8"];
export const PLAYED_EPISODE = ["e25"];

// Where the focus is: its row, its link, its number in the row, and how much of it can be seen.
export const LOOK = `(() => {
  const item = document.activeElement, box = item.getBoundingClientRect();
  const zone = item.closest("[data-row],[data-grid]");
  const spot = document.querySelector("[data-spot]");
  const top = spot && getComputedStyle(spot).position === "sticky" && !spot.contains(item)
    && box.top + scrollY > spot.offsetTop ? spot.getBoundingClientRect().bottom : 0;
  const seen = Math.max(0, Math.min(box.bottom, innerHeight) - Math.max(box.top, top)) / box.height
    * Math.max(0, Math.min(box.right, innerWidth) - Math.max(box.left, 0)) / box.width;
  const all = zone ? [...zone.querySelectorAll("a,button:not([disabled]),input")] : [item];
  return { row: zone && zone.id, link: item.getAttribute("href"), at: all.indexOf(item), seen, tag: item.tagName,
    text: item.innerText.trim(), left: Math.round(box.left), top: Math.round(box.top), scroll: Math.round(scrollY) };
})()`;

// Notes at every frame how much of the focused tile can be seen, until `stopWatching()` returns the shares.
export const WATCH = `(() => {
  const shares = [];
  let on = true;
  const look = () => { shares.push(${LOOK}.seen); if (on) requestAnimationFrame(look); };
  requestAnimationFrame(look);
  window.stopWatching = () => { on = false; return shares; };
})()`;

// Notes the longest time between two pictures: on a busy machine a page may stand still for long.
const NOTE_GAPS = `(() => {
  let last = Date.now();
  window.stalled = 0;
  const look = () => {
    const now = Date.now();
    window.stalled = Math.max(window.stalled, now - last);
    last = now;
    requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
})()`;

// The page's clock, which stands still but for `pass(ms)`: that lets the time pass while the page goes on drawing.
const CLOCK = `(() => {
  let now = Date.now();
  Date.now = () => now;
  window.jump = (ms) => { now += ms; };
  window.pass = (ms) => new Promise((done) => {
    const step = () => {
      if (ms <= 0) return requestAnimationFrame(() => done(true));
      now += Math.min(ms, 100);
      ms -= 100;
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
})()`;

/** Puts the cookie with what was played into the page's browser. */
export const remember = (page, address, played) => page.call("Network.setCookie",
  { url: address, name: "played", value: played.join("."), path: "/", httpOnly: true, sameSite: "Lax" });

/** A browser. Each run gets a page and servers of its own, so that none can depend on another. */
export async function stage(options) {
  const browser = await launch(options);
  return {
    browser,

    /** Runs the steps on a fresh page, and fails if its script threw. With `clock`, time passes in the page only when
     *  the steps say so with `page.pass(ms)`, so that a busy machine changes nothing. `page.away(ms)` is as when the page
     *  was hidden that long: a browser without a window hides nothing. `order` is for the stand-in, see
     *  its `Order`, before the page opens,
     *  `pictures` for `serve`. */
    async on(screen, path, steps, { clock = false, played = PLAYED, order, pictures } = {}) {
      const server = await serve({ pictures });
      if (order) await server.order(order);
      const page = await browser.page(screen);
      page.pass = async (ms) => { // when the page is left meanwhile, all of the time passes on the next one
        await page.until(`(() => {
          if (window.passed === undefined && document.readyState === "complete") {
            window.passed = false;
            pass(${ms}).then(() => { window.passed = true; });
          }
          return window.passed;
        })()`);
        await page.run("delete window.passed").catch(() => {});
      };
      page.away = (ms) => page.run(`(() => {
        const state = (value) => { Object.defineProperty(document, "visibilityState", { value, configurable: true });
          document.dispatchEvent(new Event("visibilitychange")); };
        state("hidden"); jump(${ms}); state("visible"); })()`);
      page.look = async () => {
        await page.still();
        return page.run(LOOK);
      };
      try {
        await page.call("Page.addScriptToEvaluateOnNewDocument", { source: clock ? CLOCK : NOTE_GAPS });
        if (played.length) await remember(page, server.address, played);
        await page.open(server.address + path);
        await steps(page, server);
        assert.deepEqual(page.errors, []);
      } catch (error) {
        const state = `[location.pathname + location.search, document.activeElement.innerText.slice(0, 40), "stood still for up to " + (window.stalled || 0) + " ms"]`;
        const [where, focus, stalled] = await page.run(state).catch(() => ["no answer"]);
        error.message += `\nThe page was ${where}, the focus on ${JSON.stringify(focus)}; it ${stalled}.`;
        throw error;
      } finally {
        await page.close();
        server.close();
      }
    },

    close: () => browser.close(),
  };
}
