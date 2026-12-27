// What the pages do beyond moving: playing, keeping up with the library, and never coming back to what is
// gone. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { sleep } from "./browser.mjs";
import { COMPUTER, PHONE, SCREENS, TABLET, TV, stage } from "./stage.mjs";

let plain; // an Android WebView loads every page again
let keeping; // phones and computers keep pages in memory
before(async () => { [plain, keeping] = [await stage(), await stage({ memory: true })]; });
after(() => Promise.all([plain?.close(), keeping?.close()]));

const PICTURE = "/9j/4AAQSkZJRgABAgAAAQABAAD//gAQTGF2YzYzLjI0LjEwMAD/2wBDAAgEBAQEBAUFBQUFBQYGBgYGBgYGBgYGBgYHBwcICAgHBwcGBgcHCAgICAkJCQgICAgJCQoKCgwMCwsODg4RERT/xABMAAEBAAAAAAAAAAAAAAAAAAAABgEBAQAAAAAAAAAAAAAAAAAABgcQAQAAAAAAAAAAAAAAAAAAAAARAQAAAAAAAAAAAAAAAAAAAAD/wAARCAAQABADASIAAhEAAxEA/9oADAMBAAIRAxEAPwCLAE1/f//Z";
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

/** A folder with pictures for the stand-in, for as long as the test `t` takes. */
function drawn(t) {
  const folder = mkdtempSync(join(tmpdir(), "pictures-"));
  t.after(() => rmSync(folder, { recursive: true }));
  for (let i = 0; i < 8; i++) for (const shape of ["wide", "poster"]) writeFileSync(join(folder, `${shape}-${i}.jpg`), PICTURE, "base64");
  return folder;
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

  test("a player that comes up late takes back what was said", () => plain.on(TV, "/film/3", async (page) => {
    await page.run(`window.setTimeout = ((real) => (done, ms, ...rest) => real(done, ms > 3000 ? 300 : ms, ...rest))(window.setTimeout); 0`);
    await page.key("Enter");
    await page.until(`(${NOTICE}).startsWith("Just Player didn't open")`);
    await page.run(`dispatchEvent(new Event("blur"))`);
    assert.equal(await page.run(NOTICE), "");
  }));

  test("Play on a film that was just deleted says that it isn't there", () => plain.on(TV, "/film/3", async (page, { order }) => {
    await order({ take: "3" });
    await page.key("Enter");
    await page.until(`document.querySelector("h1").textContent === "It isn't there any more"`);
  }));

  test("when the server is away, Play says so and nothing opens, whatever a proxy answers", async () => {
    for (const proxy of [502, 404]) {
      await plain.on(TV, "/film/3", async (page, { order }) => {
        await order({ away: true, proxy });
        await page.key("Enter");
        await page.until(`(${NOTICE}).includes("can't be reached now")`);
        assert.deepEqual(page.opened, []);
        await order({ away: false });
        await page.key("Enter");
        await opens(page, "intent://");
      });
    }
  });

  test("when the server is of another version, Play leads to the page that says so", () => plain.on(TV, "/film/3", async (page, { order }) => {
    await order({ version: "another" });
    await page.key("Enter");
    await page.until(`document.body.innerText.includes("Update both")`);
  }));
});

test("only a TV's app is shown as a TV", async () => {
  for (const [screen, tv] of [[TV, "tv"], [{ ...PHONE, agent: TV.agent }, null], [COMPUTER, null]]) {
    await plain.on(screen, "/", async (page) => assert.equal(await page.run("document.documentElement.getAttribute('data-screen')"), tv));
  }
});

describe("searching", { concurrency: 3 }, () => {
  const type = (page, text) => page.call("Input.insertText", { text });
  const titles = `[...document.querySelectorAll("#found .tile-title")].map((title) => title.textContent.toLowerCase())`;
  const all = (words) => `((titles) => titles.length && titles.every((title) => title.includes("${words}")))(${titles})`;

  test("each letter brings what fits, and going back finds the words and the place", async () => {
    for (const screen of [TV, PHONE]) {
      for (const browser of [plain, keeping]) {
        await browser.on(screen, "/", async (page) => {
          await page.run(`document.querySelector(".menu [href='/search']").click(); 0`);
          await at(page, "/search");
          await page.run(`document.querySelector("input").focus()`);
          for (const [letter, words] of [["l", "l"], ["i", "li"], ["g", "lig"], [" ", "lig"], ["h", "lig h"]]) {
            await type(page, letter);
            await page.until(words === "lig h" ? `document.querySelector(".nothing")` : all(words));
            assert.equal(await page.run("document.activeElement.tagName"), "INPUT");
          }
          assert.equal(await page.run(`document.querySelector("input").value`), "lig h");
          await page.run(`document.querySelector("input").select()`);
          await type(page, "li");
          await page.until(all("li"));
          await page.key("ArrowDown");
          await page.key("ArrowRight");
          const { row, link } = await page.look();
          assert.equal(row, "found");
          await page.key("Enter");
          await at(page, link);
          await page.run("history.back()");
          await at(page, "/search?q=li");
          await page.until(`document.activeElement.getAttribute("href") === "${link}"`);
          assert.equal(await page.run(`document.querySelector("input").value`), "li");
          await page.run("history.back()"); // however many letters it were
          await at(page, "/");
        });
      }
    }
  });

  test("an answer that comes late doesn't replace that to what was typed since", () => plain.on(TV, "/search", async (page, { order }) => {
    await page.run(`document.querySelector("input").focus()`);
    await order({ answer: 1000 });
    await type(page, "li");
    await sleep(300);
    await order({ answer: 0 });
    await type(page, "ghts");
    await page.until(all("lights"));
    await sleep(1200);
    assert.ok(await page.run(all("lights")));
  }));
});

describe("keeping up with the library", { concurrency: 3 }, () => {
  const clock = { clock: true };

  /** Makes the minute between two looks 0.3 seconds, from the next page on. */
  const oftener = (page) => page.call("Page.addScriptToEvaluateOnNewDocument",
    { source: `window.setInterval = ((real) => (done, ms) => real(done, ms / 200))(window.setInterval)` });

  test("after a TV's standby the page shows what is new, and the focus stays", () => plain.on(TV, "/", async (page, { order }) => {
    await page.keys("ArrowDown", "ArrowRight", "ArrowRight");
    const before = await page.look();
    await order({ add: 3001 });
    await order({ film: { id: "23", title: "Its Real Title" } });
    await page.away(3600000);
    await page.until(`(${LINKS("films")})[0] === "/film/3001"`);
    const { link, left, top } = await page.look();
    assert.deepEqual({ link, left, top }, { link: before.link, left: before.left, top: before.top });
    await page.until(`document.querySelector("#films [href='/film/23'] .tile-title").textContent === "Its Real Title"`);
  }, clock));

  test("artwork that comes later appears by itself while one looks on", () => plain.on(TV, "/", async (page, { order }) => {
    await oftener(page);
    await page.reload();
    await page.until(`document.readyState === "complete" && document.querySelectorAll(".tile").length && !document.querySelector("#films img")`);
    const before = await page.look();
    await order({ art: true });
    await page.until(`document.querySelector("#films img")`);
    assert.deepEqual(await page.look(), before);
  }, { order: { art: false } }));

  test("whoever comes back gets the pictures around the selected tile first, then the others in sight", async (t) => {
    // What was asked for, in this order, and how far each is from the selected tile, or null out of sight.
    const asked = `(() => {
      const middle = (box) => [box.left + box.width / 2, box.top + box.height / 2];
      const [x, y] = middle(document.activeElement.querySelector(".tile-art").getBoundingClientRect());
      const tiles = new Map([...document.images].map((image) => [image.currentSrc, image.parentElement]));
      return performance.getEntriesByType("resource").filter(({ name }) => tiles.has(name)).map(({ name, startTime }) => {
        const box = tiles.get(name).getBoundingClientRect();
        const isSeen = box.bottom > 0 && box.right > 0 && box.top < innerHeight && box.left < innerWidth;
        const [left, top] = middle(box);
        return { startTime, far: isSeen ? Math.hypot(left - x, top - y) : null };
      }).sort((a, b) => a.startTime - b.startTime // Chrome's clock goes in steps, so several may have the same time
        || (a.far ?? Infinity) - (b.far ?? Infinity)).map(({ far }) => far);
    })()`;
    await plain.on(TV, "/films", async (page) => {
      // What Chrome still has in memory is there at once, in no order.
      await page.call("Network.enable");
      await page.call("Network.setCacheDisabled", { cacheDisabled: true });
      await page.keys(...Array(6).fill("ArrowDown"), "ArrowRight");
      const link = await page.run(`document.activeElement.getAttribute("href")`);
      await page.keys("Enter");
      await at(page, link);
      await page.key("Escape");
      await at(page, "/films");
      await page.until(`(${asked}).includes(null) && [...document.images].filter((image) => image.currentSrc)
        .every((image) => image.complete)`); // those further down come too
      const order = await page.run(asked);
      const seen = order.slice(0, order.indexOf(null));
      assert.ok(seen[0] < 1, `the selected one, not ${JSON.stringify(order)}`);
      assert.ok(seen.length > 6 && order.slice(seen.length).every((far) => far === null), JSON.stringify(order));
      assert.ok(seen.every((far, i) => !i || far > seen[i - 1] - 1), JSON.stringify(seen));
    }, { pictures: drawn(t) });
  });

  test("pictures that failed once come as soon as the server gives them", async (t) => {
    const pictures = drawn(t);
    await plain.on(TV, "/", async (page) => {
      await page.call("Network.enable");
      await page.call("Network.setBlockedURLs", { urls: ["*/art/*"] });
      await oftener(page);
      await page.open(`${await page.run("location.origin")}/films`);
      const hidden = `[...document.images].filter((image) => getComputedStyle(image).visibility === "hidden").length`;
      await page.until(`${hidden} > 5`);
      await page.call("Network.setBlockedURLs", { urls: [] });
      await page.until(`${hidden} === 0 && [...document.images].slice(0, 5).every((image) => image.naturalWidth)`);
    }, { pictures });
  });

  test("what was said when no player came up stays while nothing new comes", () => plain.on(TV, "/film/3", async (page) => {
    await oftener(page);
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.setTimeout = ((real) => (done, ms, ...rest) => real(done, ms > 3000 ? 300 : ms, ...rest))(window.setTimeout)` });
    await page.reload();
    await page.until(`document.readyState === "complete" && ${FOCUS} === "Play"`);
    await page.key("Enter");
    await page.until(`(${NOTICE}).startsWith("Just Player didn't open")`);
    await sleep(1000);
    assert.match(await page.run(NOTICE), /^Just Player didn't open/);
    assert.equal(await page.run(FOCUS), "Play");
  }));

  test("a page that changed and changed back shows each state, with what can be pressed in it", () => plain.on(TV, "/film/2", async (page, { order }) => {
    const words = "document.querySelector('main').innerText";
    const title = async (title) => {
      await order({ film: { id: "2", title } });
      await page.away(3600000);
      await page.until(`document.querySelector("h1").textContent === "${title}"`);
    };
    const first = await page.run("document.querySelector('h1').textContent");
    for (const now of ["Other Words", first, "Other Words"]) await title(now);
    await title(first);
    // Its disk goes and comes back.
    for (let i = 0; i < 2; i++) {
      await order({ film: { id: "2", available: false } });
      await page.away(3600000);
      await page.until(`(${words}).includes("offline") && !document.querySelector("[data-play]")`);
      await order({ film: { id: "2", available: true } });
      await page.away(3600000);
      await page.until(`!(${words}).includes("offline") && document.querySelector("[data-play]")`);
    }
  }, clock));

  for (const [name, order, act] of [
    ["finds out that it is gone", { take: "3" }, (page) => page.away(3600000)],
    ["hears late which player to open", {}, (page) => page.key("Enter")],
  ]) {
    test(`a page that ${name} doesn't undo the way the person takes meanwhile`, () => plain.on(TV, "/film/3", async (page, server) => {
      await server.order(order);
      await page.run(`window.fetch = ((real) => async (...asked) => {
        const answer = await real(...asked);
        window.asked = true;
        await new Promise((done) => setTimeout(done, 800));
        return answer;
      })(window.fetch)`);
      await act(page);
      await page.until("window.asked");
      await server.order({ hangs: true }); // the next page takes its time
      await page.key("Escape");
      await sleep(1500);
      await server.order({ hangs: false });
      await page.until(`document.readyState === "complete" && document.querySelector("h1, .tile")`);
      assert.equal(await page.run(WHERE), "/films");
      assert.deepEqual(page.opened.filter((url) => url.startsWith("intent:")), []);
    }, clock));
  }

  test("a page that says something is gone stays as it is", () => plain.on(TV, "/", async (page) => {
    await oftener(page);
    await page.open(`${await page.run("location.origin")}/film/none`);
    await page.run("window.stays = true");
    await sleep(1500);
    assert.equal(await page.run("window.stays"), true);
  }));

  test("an open page of a video that became a film goes on to the film", () => plain.on(TV, "/video/v7", async (page, { order }) => {
    await order({ read: true });
    await page.away(60000);
    await at(page, "/film/v7");
    assert.equal(await page.run(FOCUS), "Play");
  }, clock));

  test("the question before deleting is never touched", () => plain.on(TV, "/delete?item=0", async (page) => {
    const before = await page.run(`document.querySelector("[name=shown]").value`);
    await page.away(3600000);
    await page.pass(1500);
    assert.equal(await page.run(`document.querySelector("[name=shown]").value`), before);
    assert.equal(await page.run(FOCUS), "Keep");
  }, clock));

  test("a page that can't reach the server comes back by itself, at the place it had", async () => {
    for (const proxy of [502, 404, 403]) {
      await plain.on(TV, "/films", async (page, { order }) => {
        await page.keys("ArrowDown", "ArrowRight");
        const { link } = await page.look();
        await order({ away: true, proxy });
        await page.reload();
        await page.until(`document.querySelector("h1").textContent === "The library can't be reached"`);
        await order({ away: false });
        await page.until(`document.querySelectorAll(".tile").length > 100`, 8000);
        assert.equal((await page.look()).link, link);
      });
    }
  });

  test("an open page stays while a proxy answers for the server", () => plain.on(TV, "/film/3", async (page, { order }) => {
    await order({ away: true, proxy: 404 });
    await page.run("window.first = true");
    const asked = page.run(`new Promise((done) => { const real = fetch; window.fetch = async (...asked) => {
      const answer = await real(...asked); setTimeout(done, 300, answer.status); return answer; }; })`);
    await page.away(3600000);
    assert.equal(await asked, 503);
    assert.equal(await page.run("window.first"), true);
  }, { clock: true }));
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
        // It is the page it began from, at the place one had there, with the pages about the film behind it.
        await page.until(`!(${LINKS("grid")}).includes("/film/1") && document.activeElement.getAttribute("href") === "/film/2"
          && document.documentElement.style.opacity === "" && navigation.currentEntry.index === 0`);
        assert.deepEqual((await seen()).deleted, ["item=1"]);
      }, { clock: true });
      await set().on(TV, "/series/s1", async (page, { seen }) => {
        await page.run(`location.href = "/episode/e37"; 0`);
        await at(page, "/episode/e37");
        await page.keys("ArrowRight", "ArrowRight", "Enter");
        await at(page, "/delete?item=e37");
        await confirm(page);
        await page.until(`${WHERE} === "/series/s1" && !(${LINKS("season-3")}).includes("/episode/e37")
          && document.documentElement.style.opacity === "" && navigation.currentEntry.index === 0`);
        assert.deepEqual((await seen()).deleted, ["item=e37"]);
      }, { clock: true });
    });
  }

  // A page one comes back to asks the server more than once whether it is still there. Whichever answer comes first, one
  // way is taken.
  for (const [name, set] of [["loads pages again", () => plain], ["keeps them in memory", () => keeping]]) {
    test(`where the page it goes on to wasn't seen before, Back goes past the film and its question, in a browser that ${name}`, async () => {
      for (const waits of [[0, 0], [400, 0], [0, 400], [150, 160]]) {
        await set().on(TV, "/", async (page) => {
          await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `{
            const waits = ${JSON.stringify(waits)}, real = window.fetch;
            window.fetch = async (...asked) => {
              const wait = asked[0] === location.href ? waits.shift() || 0 : 0;
              const answer = await real(...asked);
              await new Promise((done) => setTimeout(done, wait));
              return answer;
            };
          }` });
          await page.reload();
          await at(page, "/");
          await page.until(`${FOCUS}.startsWith("Harbour Lights")`);
          await page.key("Enter");
          await at(page, "/film/0");
          await page.keys("ArrowRight", "Enter");
          await at(page, "/delete?item=0");
          await confirm(page);
          await at(page, "/films");
          await page.run("history.back()");
          await at(page, "/");
        }, { clock: true });
      }
    });
  }

  for (const [name, set] of [["loads pages again", () => plain], ["keeps them in memory", () => keeping]]) {
    test(`Back to a film that was the tab's first page says that it isn't there, in a browser that ${name}`, async () => {
      // Played before or not: a link to a player or a playlist counts as a page that comes, for a while.
      for (const [screen, path, isPlayed] of [[TV, "/film/0"], [TV, "/film/0", true], [COMPUTER, "/film/0", true], [TV, "/episode/e25"]]) {
        await set().on(screen, path, async (page) => {
          await page.call("Page.resetNavigationHistory"); // or an empty page would come before it
          await page.run(`${FOCUS} === "Play" || document.querySelector("[data-play]").focus()`);
          if (isPlayed) {
            await page.key("Enter");
            await opens(page, screen === TV ? "intent:" : "http");
            await sleep(200);
          }
          await page.keys(...Array(path === "/film/0" ? 1 : 2).fill("ArrowRight"), "Enter");
          await page.until(`(${WHERE}).startsWith("/delete?") && document.readyState === "complete"`);
          await confirm(page);
          await page.until(`!(${WHERE}).startsWith("/delete") && document.readyState === "complete"`);
          const list = await page.run(WHERE);
          await page.run(`location.href = "/"; 0`); // and Home, which stands between here
          await at(page, "/");
          await page.run("history.back()");
          await at(page, list);
          await page.run("history.back()");
          await page.until(`${WHERE} === "${path}" && document.querySelector("h1").textContent === "It isn't there any more"
            && document.documentElement.style.opacity === ""`, 4000);
          assert.equal(await page.run("navigation.currentEntry.index"), 0);
          await page.run("window.stays = true");
          await sleep(1500);
          assert.equal(await page.run("window.stays"), true, "it was loaded again");
        }, { clock: true });
      }
    });
  }

  // Not every browser tells a page that it is about to be left.
  for (const tells of [true, false]) {
    test(`Back past what is gone waits for a page that takes long, in a browser that ${tells ? "tells" : "doesn't tell"} when it leaves`, () =>
      plain.on(TV, "/delete?item=2", async (page, { order }) => { // the browser keeps no question
        await page.open(`${await page.run("location.origin")}/film/3`);
        await page.keys("ArrowRight", "Enter");
        await at(page, "/delete?item=3");
        await confirm(page);
        await at(page, "/films");
        await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `{
          addEventListener("beforeunload", (event) => {
            sessionStorage.setItem("left", [sessionStorage.getItem("left"), location.pathname].filter(Boolean).join());
            if (!${tells}) event.stopImmediatePropagation();
          });
          const real = window.fetch;
          window.fetch = async (...asked) => {
            const answer = await real(...asked);
            window.asked = answer.status;
            await new Promise((done) => setTimeout(done, 600));
            return answer;
          };
        }` });
        await page.run("history.go(-2)");
        await page.until(`${WHERE} === "/film/3" && window.asked === 404`);
        await order({ hangs: true });
        await sleep(3000);
        await order({ hangs: false });
        await at(page, "/delete?item=2");
        // Chrome goes on where it goes to even when the page is loaded again meanwhile; others may not.
        assert.equal(await page.run(`sessionStorage.getItem("left")`), "/film/3", "it was left more than once");
      }, { clock: true }));
  }

  test("a page of what is gone that couldn't be shown for lack of an answer is passed too, once there is one", () => plain.on(TV, "/", async (page, { order }) => {
    await page.key("Enter");
    await at(page, "/film/0");
    await page.keys("ArrowRight", "Enter");
    await at(page, "/delete?item=0");
    await confirm(page);
    await at(page, "/films");
    await order({ away: true });
    await page.run("history.back()"); // the browser keeps no question
    await page.until(`${WHERE} === "/delete?item=0" && document.querySelector("h1").textContent === "The library can't be reached"`);
    await order({ away: false });
    await at(page, "/");
  }, { clock: true }));

  test("files that changed bring the question again, which says so once", () => keeping.on(TV, "/film/0", async (page, { order, seen }) => {
    await page.keys("ArrowRight", "Enter");
    await at(page, "/delete?item=0");
    await order({ changed: true });
    await confirm(page);
    await page.until(`document.querySelector(".notice")?.textContent.startsWith("Nothing was deleted") && ${FOCUS} === "Keep"`);
    assert.deepEqual((await seen()).deleted, []);
    await page.reload();
    await page.until(`!document.querySelector(".notice") && ${FOCUS} === "Keep"`);
    await confirm(page);
    await at(page, "/films");
    assert.deepEqual((await seen()).deleted, ["item=0"]);
  }, { clock: true }));

  test("after files changed, Keep and then Back lead where they did before", () => plain.on(TV, "/films", async (page, { order }) => {
    await page.keys("ArrowRight", "Enter");
    await at(page, "/film/1");
    await page.keys("ArrowRight", "Enter");
    await at(page, "/delete?item=1");
    await order({ changed: true });
    await confirm(page);
    await page.until(`document.querySelector(".notice") && ${FOCUS} === "Keep"`);
    await page.key("Enter");
    await at(page, "/film/1");
    await page.run("history.back()");
    await at(page, "/films");
  }, { clock: true }));

  test("Back hides nothing that wasn't deleted, and what was for a second at most while the server says nothing", () =>
    plain.on(TV, "/film/2", async (page, { order }) => {
      const origin = await page.run("location.origin");
      await page.open(`${origin}/film/3`);
      await page.open(`${origin}/delete?item=3`);
      await confirm(page);
      await at(page, "/films");
      await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.shades = [];
        new MutationObserver(() => shades.push(document.documentElement.style.opacity))
          .observe(document, { subtree: true, attributes: true, attributeFilter: ["style"] })` });
      await order({ hangs: true }); // the pictures too, so that no page is complete meanwhile
      await page.run("history.go(-3)");
      await page.until(`${WHERE} === "/film/2" && document.readyState !== "loading"`);
      assert.ok(!(await page.run("window.shades")).includes("0"), "a film that is still there was hidden");
      await page.run("history.forward()");
      await page.until(`${WHERE} === "/film/3" && document.readyState !== "loading"`);
      await page.until(`document.documentElement.style.opacity === ""`, 3000);
      await order({ hangs: false });
      await at(page, "/film/2");
    }, { clock: true }));

  test("a page of something gone that is opened by its address says so", () => plain.on(TV, "/film/none", async (page) => {
    assert.equal(await page.run(`document.querySelector("h1").textContent`), "It isn't there any more");
    assert.equal(await page.run(FOCUS), "Home");
  }));
});
