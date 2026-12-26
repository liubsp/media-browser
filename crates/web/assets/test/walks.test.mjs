// What people do every day, by remote and by thumb: each press is written out, so that none is added unseen. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { PHONE, TV, stage } from "./stage.mjs";

let set; // as in the TV's app, which loads every page again
let keeping; // phones and computers keep pages in memory
before(async () => { [set, keeping] = [await stage(), await stage({ memory: true })]; });
after(() => Promise.all([set?.close(), keeping?.close()]));

const FOCUS = "document.activeElement.innerText.trim()";
const at = (page, path, more = "true") => page.until(`location.pathname + location.search === ${JSON.stringify(path)}
  && document.readyState === "complete" && document.documentElement.style.opacity === "" && ${more}`);
const link = (href) => `document.activeElement.getAttribute("href") === "${href}"`;
const back = (page, path, more) => page.run("history.back()").then(() => at(page, path, more)); // as the remote's Back

/** Waits until a player was opened for this video. */
async function plays(page, id) {
  await page.until(`performance.getEntriesByType("resource").some(({ name }) => name.endsWith("/play/${id}"))`);
  for (let i = 0; i < 200 && !page.opened.at(-1)?.includes(`/media/${id}/`); i++) await page.run("new Promise(requestAnimationFrame)");
  assert.ok(page.opened.at(-1).includes(`/media/${id}/`), page.opened.at(-1));
}

const evening = { played: ["e27", "3", "e25"] };

describe("by remote", { concurrency: 3 }, () => {
  test("going on with yesterday's episode takes 2 presses, each next one 3", () => set.on(TV, "/", async (page) => {
    assert.deepEqual(await page.run(`[...document.querySelectorAll("#played .tile")].map((tile) => tile.getAttribute("href"))`),
      ["/episode/e27", "/film/3"]);
    await page.key("Enter");
    await at(page, "/episode/e27", `${FOCUS} === "Play"`);
    await page.key("Enter");
    await plays(page, "e27");
    for (const [next, id] of [["/episode/e28", "e28"], ["/episode/e31", "e31"]]) { // over the end of the season
      await page.keys("ArrowRight", "Enter");
      await at(page, next, `${FOCUS} === "Play"`);
      await page.key("Enter");
      await plays(page, id);
    }
    await back(page, "/", link("/episode/e31")); // where one came from, however many episodes it were
  }, evening));

  test("back on the series after an evening, the focus is on the episode one got to", () => set.on(TV, "/series/s1", async (page) => {
    assert.ok(await page.run(link("/episode/e27")));
    await page.key("Enter");
    await at(page, "/episode/e27");
    await page.keys("ArrowRight", "Enter");
    await at(page, "/episode/e28");
    await back(page, "/series/s1", link("/episode/e28"));
    // Whoever then chooses the earlier one again stays there, and comes back to that.
    await page.keys("ArrowLeft", "ArrowUp", "ArrowDown");
    assert.ok(await page.run(link("/episode/e27")));
    await page.key("Enter");
    await at(page, "/episode/e27");
    await back(page, "/series/s1", link("/episode/e27"));
  }, evening));

  test("so it is when the evening went over the end of a season", async () => {
    for (const browser of [set, keeping]) {
      await browser.on(TV, "/series/s1", async (page) => {
        await page.key("Enter");
        await at(page, "/episode/e27", `${FOCUS} === "Play"`);
        for (const id of ["e28", "e31", "e32"]) {
          await page.key("Enter");
          await plays(page, await page.run(`location.pathname.split("/").pop()`));
          await page.keys("ArrowRight", "Enter");
          await at(page, `/episode/${id}`, `${FOCUS} === "Play"`);
        }
        await back(page, "/series/s1", link("/episode/e32"));
        const { seen } = await page.look();
        assert.ok(seen > 0.99);
        await page.reload();
        await at(page, "/series/s1", link("/episode/e32"));
        // The other season still has its place.
        await page.keys("ArrowUp", "ArrowDown");
        assert.ok(await page.run(link("/episode/e32")));
      }, evening);
    }
  });

  test("a page the app kept has its focus again, which an Android WebView took away without a word", () => keeping.on(TV, "/", async (page) => {
    await page.keys("ArrowDown", "ArrowRight", "ArrowRight");
    const film = await page.run(`document.activeElement.getAttribute("href")`);
    await page.run(`addEventListener("pagehide", () => {
      window.kept = true;
      addEventListener("focusout", (event) => event.stopImmediatePropagation(), { capture: true, once: true });
      const { requestAnimationFrame: real } = window;
      window.requestAnimationFrame = () => 0; // nothing notices
      document.activeElement.blur();
      window.requestAnimationFrame = real;
    }); 0`);
    await page.key("Enter");
    await at(page, film, `${FOCUS} === "Play"`);
    await back(page, "/", `window.kept && ${link(film)}`);
  }));

  test("a film by its first letter: 6 presses and the way down the letters", () => set.on(TV, "/", async (page) => {
    await page.keys("ArrowUp", "ArrowRight", "Enter");
    await at(page, "/films", `document.activeElement.matches(".tile")`);
    await page.key("ArrowLeft");
    const letters = await page.run(`[...document.querySelectorAll("#letters a")].map((letter) => letter.innerText)`);
    assert.equal(await page.run(FOCUS), letters[0]);
    const down = letters.indexOf("H");
    await page.keys(...Array(down).fill("ArrowDown"), "Enter");
    await page.until(`document.activeElement.querySelector(".tile-title")?.textContent.startsWith("H")`);
    const film = await page.run(`document.activeElement.getAttribute("href")`);
    await page.key("Enter");
    await at(page, film, `${FOCUS} === "Play"`);
    await back(page, "/films", link(film));
    let from = "";
    for (let i = 0; i < 6 && await page.run(`!document.activeElement.closest("#letters")`); i++) {
      from = await page.run(`document.activeElement.querySelector(".tile-title").textContent`);
      await page.key("ArrowLeft");
    }
    assert.equal(await page.run(FOCUS), from[0], "the letters are entered where one is");
  }, { order: { sort: true } }));

  test("the newest film takes 3 presses, and the newest series 4, which begins where one was", async () => {
    await set.on(TV, "/", async (page) => {
      await page.keys("ArrowDown", "Enter");
      await at(page, "/film/20", `${FOCUS} === "Play"`);
      await page.key("Enter");
      await plays(page, "20");
      await back(page, "/", link("/film/20"));
    }, evening);
    await set.on(TV, "/", async (page) => {
      await page.keys("ArrowDown", "ArrowDown", "Enter");
      await at(page, "/series/s1", link("/episode/e27"));
    }, evening);
  });

  test("refreshing takes 7 presses, and one step back shows what came", () => set.on(TV, "/", async (page) => {
    await page.keys("ArrowUp", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowRight", "Enter");
    await at(page, "/more", `document.activeElement.id === "refresh"`);
    await page.key("Enter");
    await page.until(`document.querySelector("#refresh .entry-note").textContent === "2 new videos"`);
    await back(page, "/", `document.querySelector("#films .tile").getAttribute("href") === "/film/3001"`);
    assert.equal(await page.run(FOCUS), "More");
  }));

  test("all of More is on the screen at once", () => set.on(TV, "/more", async (page) => {
    assert.ok(await page.run(`document.querySelector("#change .button").getBoundingClientRect().bottom < innerHeight * 0.95`));
  }));

  test("a video in a folder: each step back is one level up, at the place one had", () => set.on(TV, "/", async (page) => {
    await page.keys("ArrowUp", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowRight", "Enter");
    await at(page, "/more");
    await page.keys("ArrowDown", "Enter");
    await at(page, "/folders");
    await page.keys("ArrowDown", "ArrowDown");
    const folder = await page.run("document.activeElement.pathname");
    await page.key("Enter");
    await at(page, folder);
    await page.key("Enter");
    await at(page, "/film/2", `${FOCUS} === "Play"`);
    await back(page, folder, link("/film/2"));
    await page.key("Escape");
    await at(page, "/folders", `document.activeElement.pathname === "${folder}"`);
    await page.key("Escape");
    await at(page, "/more", `document.activeElement.id === "folders"`);
    await back(page, "/");
  }));

  test("deleting a season ends on the series, one step from where it was opened", () => set.on(TV, "/series", async (page, { seen }) => {
    await page.key("Enter");
    await at(page, "/series/s1", link("/episode/e27"));
    await page.keys("ArrowUp", "ArrowUp", "ArrowUp", "ArrowRight", "Enter");
    await at(page, "/series/s1/delete");
    await page.keys("ArrowDown", "Enter");
    await at(page, "/delete?series=s1&season=2", `${FOCUS} === "Keep"`);
    await page.key("ArrowRight");
    await page.pass(1100);
    await page.key("Enter");
    await at(page, "/series/s1", `!document.getElementById("season-2") && document.activeElement !== document.body`);
    assert.deepEqual((await seen()).deleted, ["series=s1&season=2"]);
    await back(page, "/series", link("/series/s1"));
  }, { ...evening, clock: true }));
});

describe("by thumb", { concurrency: 3 }, () => {
  /** Taps the control with these words, or that a selector finds. */
  const tap = async (page, what) => {
    const found = /^[#.[]/.test(what) ? `document.querySelector(${JSON.stringify(what)})`
      : `[...document.querySelectorAll("a, button")].find((one) => one.innerText.trim() === ${JSON.stringify(what)})`;
    const [x, y, inView] = await page.run(`(() => { const box = ${found}.getBoundingClientRect();
      const [x, y] = [box.left + box.width / 2, box.top + box.height / 2]; return [x, y, x > 0 && x < innerWidth && y > 0 && y < innerHeight]; })()`);
    assert.ok(inView, `${what} is out of sight`);
    await page.tap(x, y);
  };

  test("an episode and the next one", () => set.on(PHONE, "/", async (page) => {
    await tap(page, "#played .tile");
    await at(page, "/episode/e27");
    await tap(page, "Play");
    await plays(page, "e27");
    await tap(page, "Next episode");
    await at(page, "/episode/e28");
    await tap(page, "Play");
    await plays(page, "e28");
    await back(page, "/");
  }, evening));

  test("refreshing, and a video in a folder", () => set.on(PHONE, "/", async (page) => {
    await tap(page, "More");
    await at(page, "/more");
    await tap(page, "#refresh");
    await page.until(`document.querySelector("#refresh .entry-note").textContent === "2 new videos"`);
    await tap(page, "#folders");
    await at(page, "/folders");
    await tap(page, ".entry");
    await page.until(`document.querySelector(".path") && document.readyState === "complete"`);
    await tap(page, ".entry");
    await at(page, "/film/3001");
    await tap(page, "Play");
    await plays(page, "3001");
  }));

  test("a film by its first letter", () => set.on(PHONE, "/", async (page) => {
    await tap(page, "Films");
    await at(page, "/films");
    await tap(page, "H");
    await page.still();
    const film = await page.run(`(() => { const tile = [...document.querySelectorAll(".tile")].find((tile) => tile.getBoundingClientRect().top > 0
      && tile.querySelector(".tile-title").textContent.startsWith("H")); tile.id = "wanted"; return tile.getAttribute("href"); })()`);
    await tap(page, "#wanted");
    await at(page, film);
  }, { order: { sort: true } }));

  test("the buttons of an episode stand beside each other", async () => {
    for (const width of [360, 390]) {
      await set.on({ ...PHONE, width }, "/episode/e25", async (page) => {
        const tops = await page.run(`[...document.querySelectorAll(".actions .button")].map((button) => button.getBoundingClientRect().top)`);
        assert.equal(tops.length, 3);
        assert.equal(new Set(tops).size, 1, `${tops} at ${width}`);
      });
    }
  });

  test("every entry of the menu has room for a thumb", async () => {
    for (const width of [360, 390]) {
      await set.on({ ...PHONE, width }, "/", async (page) => {
        const sizes = await page.run(`[...document.querySelectorAll(".menu a")].map((entry) => {
          const box = entry.getBoundingClientRect(); return [box.width, box.height, entry.scrollWidth - entry.clientWidth]; })`);
        assert.equal(sizes.length, 5);
        for (const [wide, high, cut] of sizes) assert.ok(wide >= 60 && high >= 48 && cut <= 0, `${wide} by ${high}, ${cut} cut`);
      });
    }
  });
});
