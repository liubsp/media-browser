// Refreshing the library on the page More, and what is new coming into the pages while they are looked at. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { sleep } from "./browser.mjs";
import { COMPUTER, PHONE, SMALL_PHONE, TV, stage } from "./stage.mjs";

let set;
before(async () => { set = await stage({ memory: true }); });
after(() => set?.close());

const BUTTON = `document.getElementById("refresh")`;
const NOTE = `${BUTTON}.querySelector(".entry-note").textContent`;
const IDLE = "Looks for new videos right now";
const STATUS = `document.querySelector("[role=status]").textContent`;
const LINKS = (row) => `[...document.querySelectorAll("#${row} .tile, #${row} .entry")].map((tile) => tile.getAttribute("href"))`;
const press = (page) => page.run(`${BUTTON}.click()`);
const HOUR = 3600000;

/** `finds`: what the look finds, see `Finds` in the stand-in for the server. */
const on = (screen, path, finds, steps, options = {}) =>
  set.on(screen, path, steps, { ...options, order: { finds, ...options.order } });
const SLOW = { order: { look: 60000 } }; // the look then ends when the test says so
const CLOCK = { clock: true };

describe("refreshing", { concurrency: 3 }, () => {
  test("it has the focus, says how it goes and then what came of it, and that stays", async () => {
    for (const [finds, words] of [["new", "2 new videos"], ["nothing", "Nothing new"], ["gone", "1 video gone"],
      ["attic", `The disk "Attic" didn't answer`], ["disks", "2 disks didn't answer"],
      ["all", `2 new videos, 1 video gone, the disk "Attic" didn't answer`], ["broken", "The server's answer can't be understood"]]) {
      await on(TV, "/more", finds, async (page) => {
        assert.deepEqual(await page.run(`[document.activeElement === ${BUTTON}, ${NOTE}, ${STATUS}]`), [true, IDLE, ""]);
        await page.run(`window.said = []; new MutationObserver(() => said.push(${NOTE})).observe(${BUTTON}, { childList: true, subtree: true })`);
        await page.key("Enter");
        await page.until(`${STATUS} === ${JSON.stringify(words)}`);
        assert.deepEqual(await page.run("said"), ["Refreshing…", words]);
        assert.equal(await page.run(`document.activeElement === ${BUTTON}`), true);
      });
    }
  });

  test("it says so when a proxy answers for the server, or when that is of another version", async () => {
    for (const [order, words] of [[{ away: true, proxy: 404 }, "The server didn't answer"],
      [{ version: "another" }, "The server and these pages are of different versions"]]) {
      await on(TV, "/more", "new", async (page) => {
        await press(page);
        await page.until(`${STATUS} === ${JSON.stringify(words)}`);
      }, { order });
    }
  });

  test("the pages one comes back to show what is new and not what went, as the server does", async () => {
    for (const [path, row] of [["/", "added"], ["/films", "grid"], ["/folders", "entries"]]) {
      for (const finds of ["new", "gone"]) {
        await on(COMPUTER, path, finds, async (page) => {
          const old = await page.run(LINKS(row));
          await page.run(`location.href = "/more"; 0`);
          await page.until(`${BUTTON} && document.readyState === "complete"`);
          await press(page);
          await page.until(`!["", "Refreshing…"].includes(${STATUS})`);
          await page.run("history.back()");
          await page.until(`location.pathname === "${path}" && document.readyState === "complete"`);
          if (path !== "/folders" || finds === "new") await page.until(`(${LINKS(row)}).join() !== ${JSON.stringify(old.join())}`);
          const now = await page.run(LINKS(row));
          const parts = `[...document.querySelectorAll(".part")].map((part) => part.children.length)`;
          const heading = `document.querySelector("h1, .spot-meta").parentElement.innerText`;
          const shape = await page.run(`[${parts}, ${heading}]`);
          await page.open(`${await page.run("location.href")}?again`);
          assert.deepEqual(await page.run(LINKS(row)), now);
          assert.deepEqual(await page.run(`[${parts}, ${heading}]`), shape);
        });
      }
    }
  });

  test("a finger, a mouse and a keyboard press it too, and long words fit", async () => {
    const middle = `(() => { const box = ${BUTTON}.getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; })()`;
    for (const screen of [PHONE, SMALL_PHONE]) {
      await on(screen, "/more", "all", async (page) => {
        await page.tap(...await page.run(middle));
        await page.until(`${NOTE}.startsWith("2 new videos, 1 video gone")`);
        const [wide, cut] = await page.run(`(() => { const note = ${BUTTON}.querySelector(".entry-note");
          return [document.documentElement.scrollWidth - innerWidth, note.scrollWidth - note.clientWidth]; })()`);
        assert.ok(wide <= 0 && cut <= 0, `${wide}, ${cut}`);
      });
    }
    await on(COMPUTER, "/more", "new", async (page) => {
      await page.click(...await page.run(middle));
      await page.until(`${STATUS} === "2 new videos"`);
    });
    await on(COMPUTER, "/more", "new", async (page) => {
      await page.run(`${BUTTON}.focus()`);
      await page.key(" ");
      await page.until(`${STATUS} === "2 new videos"`);
    });
  });

  test("a second press meanwhile asks nothing, but after 5 seconds without an answer it asks again", () =>
    on(TV, "/more", "new", async (page, { order, seen }) => {
      await order({ deaf: 1 }); // as when the TV slept or the server lost its power
      const pressAfter = async (ms, asked) => {
        await page.run(`jump(${ms})`);
        await press(page);
        await sleep(200);
        assert.deepEqual([(await seen()).refreshes, await page.run(NOTE)], [asked, "Refreshing…"]);
      };
      await pressAfter(0, 1);
      await pressAfter(300, 1);
      await pressAfter(4500, 1);
      await page.run("jump(300)");
      await press(page);
      await page.until(`${STATUS} === "2 new videos"`);
      assert.equal((await seen()).refreshes, 2);
    }, CLOCK));

  test("without the script it is a form that comes back to the page", () => on(COMPUTER, "/", "new", async (page, { seen }) => {
    await page.delayScript(60000);
    await page.run(`location.href = "/more"; 0`);
    await page.until(`location.pathname === "/more" && ${BUTTON}`);
    await page.run("window.first = true");
    await press(page);
    await page.until(`location.pathname === "/more" && !window.first && ${BUTTON}`);
    assert.equal((await seen()).looks, 1);
  }));

  test("back on the page that was left while it refreshed, the button is ready", () => on(TV, "/more", "new", async (page) => {
    await press(page);
    await page.until(`${NOTE} === "Refreshing…"`);
    await page.keys("ArrowDown", "Enter");
    await page.until(`location.pathname === "/folders" && document.readyState === "complete"`);
    await page.run("history.back()");
    await page.until(`location.pathname === "/more" && document.readyState === "complete"`);
    assert.deepEqual(await page.run(`[${NOTE}, ${STATUS}]`), [IDLE, ""]);
  }, SLOW));
});

describe("what changes while one looks on", { concurrency: 3 }, () => {
  test("nothing moves when new tiles come", async () => {
    // Down to the end of a part of 120 tiles, so that the two new ones push the focused tile into the next.
    for (const [path, moves] of [["/films", [...Array(19).fill("ArrowDown"), ...Array(5).fill("ArrowRight")]],
      ["/", ["ArrowDown", "ArrowDown", ...Array(6).fill("ArrowRight")]]]) {
      await on(TV, path, "new", async (page, { order }) => {
        await page.keys(...moves);
        const before = await page.look();
        assert.ok(before.seen > 0.99);
        await order({ add: 3002 });
        await order({ add: 3001 });
        await page.away(HOUR);
        await page.until(`document.querySelector("[href='/film/3001']")`);
        const { link, left, top, seen } = await page.look();
        const wrapped = path === "/films"; // in a grid, two more tiles before it change its column
        assert.equal(link, before.link);
        assert.ok(Math.abs(top - before.top) <= 1 && (wrapped || Math.abs(left - before.left) <= 1), `${left}, ${top}, before ${before.left}, ${before.top}`);
        assert.ok(seen > 0.99);
        await page.key("ArrowLeft");
        assert.ok((await page.look()).seen > 0.99);
      }, CLOCK);
    }
  });

  test("by touch, what is on the screen stays where it is", () => on(PHONE, "/", "new", async (page, { order }) => {
    await page.run(`scrollTo(0, 500); document.querySelector("#added [data-track]").scrollLeft = 700`);
    await page.still();
    const places = `["added", "films", "series"].map((row) => [...document.querySelectorAll("#" + row + " .tile")].map((tile) =>
      [tile.getAttribute("href"), Math.round(tile.getBoundingClientRect().left), Math.round(tile.getBoundingClientRect().top)]).filter(([, left]) => left >= 0 && left < innerWidth))`;
    const before = await page.run(places);
    await order({ add: 3001 });
    await page.away(HOUR);
    await page.until(`document.querySelector("#added [href='/film/3001']")`);
    await page.still();
    assert.deepEqual(await page.run(places), before);
  }, CLOCK));

  test("when the focused video is gone, the one in its place has the focus", () => on(TV, "/films", "gone", async (page, { order }) => {
    await page.keys("ArrowDown", "ArrowDown", "ArrowDown", "ArrowRight", "ArrowRight");
    assert.equal((await page.look()).link, "/film/20");
    await order({ take: "20" });
    await page.away(HOUR);
    await page.until(`!document.querySelector("[href='/film/20']")`);
    const { link, seen } = await page.look();
    assert.equal(link, "/film/21");
    assert.ok(seen > 0.99);
  }, CLOCK));

  test("the header shows the new words of its film, whether it has the focus or not", async () => {
    const header = `["title", "text"].map((name) => document.querySelector(".spot-" + name).textContent).join()`;
    for (const screen of [TV, COMPUTER]) { // without keys nothing has the focus, and the first film stands on top
      await on(screen, "/", "nothing", async (page, { order }) => {
        await page.until(`(${header}).startsWith("Harbour Lights,")`);
        await order({ film: { id: "0", title: "The Harbour", text: "Another story." } });
        await page.away(HOUR);
        await page.until(`(${header}) === "The Harbour,Another story."`);
        await order({ film: { id: "0", text: "" } });
        await page.away(HOUR);
        await page.until(`(${header}) === "The Harbour,"`);
      }, CLOCK);
    }
  });

  test("an empty library shows its first videos", () => on(TV, "/", "new", async (page, { order }) => {
    assert.match(await page.run("document.body.innerText"), /No videos yet/);
    await order({ add: 3001 });
    await page.away(HOUR);
    await page.until(`document.querySelectorAll(".tile").length > 0`);
  }, { ...CLOCK, played: [], order: { empty: true } }));

  test("a page just opened shows a moment later what the server found because of it", () => on(TV, "/", "new", async (page, { order }) => {
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source: `window.setTimeout = ((real) => (done, ms, ...rest) => real(done, ms / 10, ...rest))(window.setTimeout)` });
    await page.call("Page.reload");
    await page.until(`document.readyState === "complete" && document.querySelector(".tile")`);
    await order({ add: 3001 });
    await page.until(`document.querySelector("#added [href='/film/3001']")`, 5000);
  }));
});
