// What the pages do beyond moving: playing, jumping by letter, keeping up with the library, and never coming back to what is
// gone. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { COMPUTER, PHONE, SCREENS, TABLET, TV, stage } from "./stage.mjs";

let plain; // an Android WebView loads every page again
let keeping; // phones and computers keep pages in memory
before(async () => { [plain, keeping] = [await stage(), await stage({ memory: true })]; });
after(() => Promise.all([plain?.close(), keeping?.close()]));

const WHERE = "location.pathname + location.search";
const FOCUS = "document.activeElement.innerText.trim()";
const NOTICE = `document.querySelector("[role=status]:not([hidden])")?.textContent ?? ""`;
const LINKS = (row) => `[...document.querySelectorAll("#${row} .tile")].map((tile) => tile.getAttribute("href"))`;
const at = (page, path) => page.until(`${WHERE} === "${path}" && document.readyState === "complete"
  && document.documentElement.style.opacity === ""`);
const middle = (selector) => `(() => { const box = document.querySelector("${selector}").getBoundingClientRect();
  return [box.left + box.width / 2, box.top + box.height / 2]; })()`;

/** Waits until a script has led the page somewhere that begins like this. */
async function opens(page, start) {
  const end = Date.now() + 20000;
  while (!page.opened.some((url) => url.startsWith(start))) {
    if (Date.now() > end) assert.fail(`${JSON.stringify(page.opened)}, not ${start}`);
    await page.run("new Promise(requestAnimationFrame)");
  }
  return page.opened.find((url) => url.startsWith(start));
}

describe("playing", { concurrency: 3 }, () => {
  test("OK on Play opens the player, and the video is the first one played", async () => {
    await plain.on(TV, "/film/3", async (page) => {
      await page.key("Enter");
      const link = await opens(page, "intent://films.example/media/3/A%20film;%20100%25%20(1).mkv#Intent;scheme=https;");
      assert.match(link, /package=com\.brouken\.player;S\.title=Ninety%20Metres%20Down;end$/);
      await page.key("Escape");
      await at(page, "/films");
      await page.keys("ArrowUp", "ArrowLeft", "Enter");
      await at(page, "/");
      assert.deepEqual(await page.run(LINKS("played")), ["/film/3"]);
    }, { played: [] });
  });

  test("a finger and a mouse play too, each device in its own way", async () => {
    await plain.on(PHONE, "/film/3", async (page) => {
      await page.tap(...await page.run(middle("[data-play]")));
      await opens(page, "intent://");
    });
    await plain.on(COMPUTER, "/film/3", async (page) => {
      await page.click(...await page.run(middle("[data-play]")));
      await opens(page, `${await page.run("location.origin")}/play/3.xspf`);
      assert.equal(await page.run("location.pathname"), "/film/3");
    });
    // An iPad says it is a Mac, and only the page can tell.
    await plain.on(TABLET, "/film/3", async (page) => {
      await page.until(`document.readyState === "complete" && !document.querySelector(".video-player")`);
      await page.tap(...await page.run(middle("[data-play]")));
      await opens(page, "vlc-x-callback://x-callback-url/stream?url=https%3A%2F%2Ffilms.example%2F");
    });
  });

  test("when no player opens the page says which one is missing, and the focus stays", () => plain.on(TV, "/film/3", async (page) => {
    await page.key("Enter");
    await page.until(`(${NOTICE}).startsWith("Just Player didn't open. Is it installed")`);
    assert.equal(await page.run(FOCUS), "Play");
    await page.key("Enter");
    await page.until(`(${NOTICE}) === ""`);
  }));

  test("when a player opens, nothing is said", () => plain.on(TV, "/film/3", async (page) => {
    await page.run(`window.setTimeout = ((real) => (done, ms, ...rest) => real(done, ms > 3000 ? 300 : ms, ...rest))(window.setTimeout); 0`);
    await page.key("Enter");
    await opens(page, "intent://");
    await page.run(`dispatchEvent(new Event("blur")); new Promise((done) => setTimeout(done, 600))`);
    assert.equal(await page.run(NOTICE), "");
  }));

  test("when the server is away, Play says so and nothing opens", () => plain.on(TV, "/film/3", async (page, { order }) => {
    await order({ away: true });
    await page.key("Enter");
    await page.until(`(${NOTICE}).includes("can't be reached now")`);
    assert.deepEqual(page.opened, []);
    await order({ away: false });
    await page.key("Enter");
    await opens(page, "intent://");
  }));
});

test("only a TV's app is shown as a TV", async () => {
  for (const [screen, tv] of [[TV, "tv"], [{ ...PHONE, agent: TV.agent }, null], [COMPUTER, null]]) {
    await plain.on(screen, "/", async (page) => assert.equal(await page.run("document.documentElement.getAttribute('data-screen')"), tv));
  }
});

test("a letter leads to its first title, at every size", async () => {
  for (const screen of SCREENS) {
    await plain.on(screen, "/films", async (page) => {
      const where = `(() => { const tile = document.getElementById(document.querySelector("#letters a:nth-child(7)").hash.slice(1));
        const box = tile.getBoundingClientRect(), spot = document.querySelector(".spot");
        const top = getComputedStyle(spot).position === "sticky" ? spot.getBoundingClientRect().bottom : 0;
        return { below: box.top - top, seen: box.bottom <= innerHeight, focused: document.activeElement === tile, history: history.length }; })()`;
      const before = await page.run(where);
      if (screen.touch) await page.tap(...await page.run(middle("#letters a:nth-child(7)")));
      else if (screen === COMPUTER) await page.click(...await page.run(middle("#letters a:nth-child(7)")));
      else {
        for (let i = 0; i < 20 && !await page.run(`document.activeElement.matches("#letters a")`); i++) await page.key("ArrowRight");
        for (let i = 0; i < 20 && !await page.run(`document.activeElement.matches("#letters a:nth-child(7)")`); i++) {
          await page.key(await page.run(`[...document.querySelectorAll("#letters a")].indexOf(document.activeElement) < 6`) ? "ArrowDown" : "ArrowUp");
        }
        await page.key("Enter");
      }
      await page.until(`(${where}).focused`);
      await page.still();
      const now = await page.run(where);
      assert.ok(now.below > -1 && now.seen, `${JSON.stringify(now)} at ${screen.width}x${screen.height}`);
      assert.equal(now.history, before.history);
    }, { order: { sort: true } });
  }
});

describe("keeping up with the library", { concurrency: 3 }, () => {
  /** As when the page was hidden that long: a browser without a window hides nothing. */
  const away = (page, ms) => page.run(`(() => {
    const state = (value) => { Object.defineProperty(document, "visibilityState", { value, configurable: true });
      document.dispatchEvent(new Event("visibilitychange")); };
    state("hidden"); jump(${ms}); state("visible"); })()`);
  const clock = { clock: true };

  test("after a TV's standby the page shows what is new, and the focus stays", () => plain.on(TV, "/", async (page, { order }) => {
    await page.keys("ArrowDown", "ArrowRight", "ArrowRight");
    const before = await page.look();
    await order({ add: 3001 });
    await order({ film: { id: "23", title: "Its Real Title" } });
    await away(page, 3600000);
    await page.until(`(${LINKS("added")})[0] === "/film/3001"`);
    const { link, left, top } = await page.look();
    assert.deepEqual({ link, left, top }, { link: before.link, left: before.left, top: before.top });
    await page.until(`document.querySelector("#added [href='/film/23'] .tile-title").textContent === "Its Real Title"`);
  }, clock));

  test("artwork that comes later appears by itself while one looks on", () => plain.on(TV, "/", async (page, { order }) => {
    // The minute between two looks, made short.
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.setInterval = ((real) => (done, ms) => real(done, ms / 200))(window.setInterval)` });
    await page.call("Page.reload");
    await page.until(`document.readyState === "complete" && document.querySelectorAll(".tile").length && !document.querySelector("#films img")`);
    const before = await page.look();
    await order({ art: true });
    await page.until(`document.querySelector("#films img")`);
    assert.deepEqual(await page.look(), before);
  }, { order: { art: false } }));

  test("an open page of a video that became a film goes on to the film", () => plain.on(TV, "/video/v7", async (page, { order }) => {
    await order({ read: true });
    await away(page, 60000);
    await at(page, "/film/v7");
    assert.equal(await page.run(FOCUS), "Play");
  }, clock));

  test("the question before deleting is never touched", () => plain.on(TV, "/delete?item=0", async (page) => {
    const before = await page.run(`document.querySelector("[name=shown]").value`);
    await away(page, 3600000);
    await page.pass(1500);
    assert.equal(await page.run(`document.querySelector("[name=shown]").value`), before);
    assert.equal(await page.run(FOCUS), "Keep");
  }, clock));

  test("a page that can't reach the server comes back by itself, at the place it had", () => plain.on(TV, "/films", async (page, { order }) => {
    await page.keys("ArrowDown", "ArrowRight");
    const { link } = await page.look();
    await order({ away: true });
    await page.call("Page.reload");
    await page.until(`document.querySelector("h1").textContent === "The library can't be reached"`);
    await order({ away: false });
    await page.until(`document.querySelectorAll(".tile").length > 100`);
    assert.equal((await page.look()).link, link);
  }));
});

describe("after deleting", { concurrency: 3 }, () => {
  /** Presses Delete on the question once it is on. */
  async function confirm(page) {
    await page.until(`${FOCUS} === "Keep"`);
    await page.key("ArrowRight");
    await page.pass(1100);
    await page.key("Enter");
  }

  for (const [name, set] of [["loads pages again", () => plain], ["keeps them in memory", () => keeping]]) {
    test(`Back goes past every page of what is gone, in a browser that ${name}`, async () => {
      await set().on(TV, "/films", async (page, { seen }) => {
        await page.keys("ArrowRight", "Enter");
        await at(page, "/film/1");
        await page.keys("ArrowRight", "Enter");
        await at(page, "/delete?item=1");
        await confirm(page);
        await at(page, "/films");
        assert.ok(!(await page.run(LINKS("grid"))).includes("/film/1"));
        // Before it stand the question, the film and the list it was opened from.
        await page.run("window.newest = true; history.back()");
        await page.until(`${WHERE} === "/films" && !window.newest && document.readyState === "complete"`);
        await page.until(`!(${LINKS("grid")}).includes("/film/1") && document.activeElement.matches(".tile")
          && document.documentElement.style.opacity === ""`);
        assert.deepEqual((await seen()).deleted, ["item=1"]);
      }, { clock: true });
      await set().on(TV, "/series/s1", async (page, { seen }) => {
        await page.run(`location.href = "/episode/e37"; 0`);
        await at(page, "/episode/e37");
        await page.keys("ArrowRight", "Enter");
        await at(page, "/delete?item=e37");
        await confirm(page);
        await at(page, "/series/s1");
        assert.ok(!(await page.run(LINKS("season-3"))).includes("/episode/e37"));
        await page.run("window.newest = true; history.back()");
        await page.until(`${WHERE} === "/series/s1" && !window.newest && document.readyState === "complete"`);
        await page.until(`!(${LINKS("season-3")}).includes("/episode/e37")`);
        assert.deepEqual((await seen()).deleted, ["item=e37"]);
      }, { clock: true });
    });
  }

  test("files that changed bring the question again, which says so once", () => keeping.on(TV, "/film/0", async (page, { order, seen }) => {
    await page.keys("ArrowRight", "Enter");
    await at(page, "/delete?item=0");
    await order({ changed: true });
    await confirm(page);
    await page.until(`document.querySelector(".notice")?.textContent.startsWith("Nothing was deleted") && ${FOCUS} === "Keep"`);
    assert.deepEqual((await seen()).deleted, []);
    await page.call("Page.reload");
    await page.until(`!document.querySelector(".notice") && ${FOCUS} === "Keep"`);
    await confirm(page);
    await at(page, "/films");
    assert.deepEqual((await seen()).deleted, ["item=0"]);
  }, { clock: true }));

  test("a page of something gone that is opened by its address says so", () => plain.on(TV, "/film/none", async (page) => {
    assert.equal(await page.run(`document.querySelector("h1").textContent`), "It isn't there any more");
    assert.equal(await page.run(FOCUS), "Home");
  }));
});
