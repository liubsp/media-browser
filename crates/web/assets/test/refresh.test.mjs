// Refreshing the library from the menu. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { sleep } from "./browser.mjs";
import { COMPUTER, PHONE, SMALL_PHONE, TV, stage } from "./stage.mjs";

let set;
before(async () => { set = await stage({ memory: true }); });
after(() => set?.close());

const BUTTON = `document.getElementById("refresh")`;
const LABEL = `${BUTTON}.innerText.trim()`;
const STATUS = `document.querySelector("[role=status]").textContent`;
const LINKS = (row) => `[...document.querySelectorAll("#${row} .tile, #${row} .entry")].map((tile) => tile.getAttribute("href"))`;
const press = (page) => page.run(`${BUTTON}.click()`);

/** `finds`: what the look finds, see `Finds` in the stand-in for the server. */
const on = (screen, path, finds, steps, options = {}) =>
  set.on(screen, path, steps, { ...options, order: { finds, ...options.order } });
const SLOW = { order: { look: 60000 } }; // the look then ends when the test says so

/** Presses the button with the arrow keys, from the first tile. */
async function pressByKeys(page) {
  for (let i = 0; i < 4 && await page.run(`!document.activeElement.closest("#menu")`); i++) await page.key("ArrowUp");
  for (let i = 0; i < 7; i++) await page.key("ArrowRight");
  assert.equal((await page.look()).text, "Refresh library");
  await page.key("Enter");
}

describe("refreshing", { concurrency: 3 }, () => {
  test("the button says how it goes and what came of it, and the focus stays on it", async () => {
    for (const [finds, words] of [["new", "2 new videos"], ["nothing", "Nothing new"], ["gone", "1 video gone"],
      ["attic", `The disk "Attic" didn't answer`], ["disks", "2 disks didn't answer"],
      ["all", `2 new videos, 1 video gone, the disk "Attic" didn't answer`], ["broken", "The server didn't answer"]]) {
      await on(TV, "/", finds, async (page) => {
        await page.run(`window.said = []; new MutationObserver(() => said.push(${LABEL})).observe(${BUTTON}, { childList: true, subtree: true })`);
        await pressByKeys(page);
        await page.until(`${STATUS} === ${JSON.stringify(words)}`);
        assert.equal(await page.run(LABEL), words);
        assert.equal(await page.run(`document.activeElement === ${BUTTON}`), true);
        assert.deepEqual(await page.run("said"), ["Refreshing…", words]);
        const cut = await page.run(`(() => { const now = document.querySelector(".refresh-now"), box = now.getBoundingClientRect();
          const menu = document.getElementById("menu").getBoundingClientRect();
          return [menu.top - box.top, box.bottom - menu.bottom, now.scrollHeight - now.clientHeight,
            ${BUTTON}.getBoundingClientRect().right - menu.right]; })()`);
        assert.ok(cut.every((by) => by < 1), `${words} is cut by ${cut}`);
        if (finds === "new") await page.until(`${LABEL} === "Refresh library" && ${STATUS} === ""`);
      });
    }
  });

  test("what came stands in its place, what went is gone, as the server shows it", async () => {
    for (const [path, row] of [["/", "added"], ["/films", "grid"], ["/folders", "entries"]]) {
      for (const finds of ["new", "gone"]) {
        await on(COMPUTER, path, finds, async (page) => {
          const old = await page.run(LINKS(row));
          await press(page);
          await page.until(`!["", "Refreshing…"].includes(${STATUS})`);
          const now = await page.run(LINKS(row));
          const parts = `[...document.querySelectorAll(".part")].map((part) => part.children.length)`;
          const heading = `document.querySelector("h1, .spot-meta").parentElement.innerText`;
          const shape = await page.run(`[${parts}, ${heading}]`);
          if (path !== "/folders" || finds === "new") assert.notDeepEqual(now, old);
          await page.open(`${await page.run("location.href")}?again`);
          assert.deepEqual(await page.run(LINKS(row)), now);
          assert.deepEqual(await page.run(`[${parts}, ${heading}]`), shape);
        });
      }
    }
  });

  test("one can go on meanwhile, and nothing moves when the new tiles come", async () => {
    // Down to the end of a part of 120 tiles, so that the two new ones push the focused tile into the next.
    for (const [path, moves] of [["/films", [...Array(19).fill("ArrowDown"), ...Array(5).fill("ArrowRight")]],
      ["/", ["ArrowDown", "ArrowDown", ...Array(6).fill("ArrowRight")]]]) {
      await on(TV, path, "new", async (page, { seen: asked, order }) => {
        await press(page);
        await page.until(`${LABEL} === "Refreshing…"`);
        await page.keys(...moves);
        const before = await page.look();
        assert.ok(before.seen > 0.99);
        await press(page);
        await sleep(200);
        assert.equal((await asked()).refreshes, 1, "a second press asked again");
        await order({ finish: true });
        await page.until(`${STATUS} === "2 new videos"`);
        const { link, left, top, seen } = await page.look();
        const wrapped = path === "/films"; // in a grid, two more tiles before it change its column
        assert.equal(link, before.link);
        assert.ok(Math.abs(top - before.top) <= 1 && (wrapped || Math.abs(left - before.left) <= 1), `${left}, ${top}, before ${before.left}, ${before.top}`);
        assert.ok(seen > 0.99);
        await page.key("ArrowLeft");
        assert.ok((await page.look()).seen > 0.99);
      }, SLOW);
    }
  });

  test("by touch, what is on the screen stays where it is", () => on(PHONE, "/", "new", async (page, { order }) => {
    await press(page);
    await page.run(`scrollTo(0, 500); document.querySelector("#added [data-track]").scrollLeft = 700`);
    await page.still();
    const places = `["added", "films", "series"].map((row) => [...document.querySelectorAll("#" + row + " .tile")].map((tile) =>
      [tile.getAttribute("href"), Math.round(tile.getBoundingClientRect().left), Math.round(tile.getBoundingClientRect().top)]).filter(([, left]) => left >= 0 && left < innerWidth))`;
    const before = await page.run(places);
    await order({ finish: true });
    await page.until(`${STATUS} === "2 new videos"`);
    await page.still();
    assert.deepEqual(await page.run(places), before);
  }, SLOW));

  test("when the focused video is gone, the one in its place has the focus", () => on(TV, "/films", "gone", async (page, { order }) => {
    await press(page);
    await page.keys("ArrowDown", "ArrowDown", "ArrowDown", "ArrowRight", "ArrowRight");
    assert.equal((await page.look()).link, "/film/20");
    await order({ finish: true });
    await page.until(`${STATUS} === "1 video gone"`);
    const { link, seen } = await page.look();
    assert.equal(link, "/film/21");
    assert.ok(seen > 0.99);
  }, SLOW));

  test("a finger, a mouse and a keyboard press it too, and a phone says it above its menu", async () => {
    const middle = `(() => { const box = ${BUTTON}.getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; })()`;
    for (const screen of [PHONE, SMALL_PHONE]) {
      await on(screen, "/films", "attic", async (page) => {
        await page.tap(...await page.run(middle));
        await page.until(`${STATUS} === 'The disk "Attic" didn\\'t answer'`);
        const [top, bottom, menu, wide] = await page.run(`(() => { const box = document.querySelector("[role=status]").getBoundingClientRect();
          return [box.top, box.bottom, document.getElementById("menu").getBoundingClientRect().top, document.documentElement.scrollWidth - innerWidth]; })()`);
        assert.ok(top > 0 && bottom < menu && wide <= 0);
        assert.equal(await page.run(LABEL), "Refresh");
      });
    }
    await on(COMPUTER, "/", "new", async (page) => {
      await page.click(...await page.run(middle));
      await page.until(`${STATUS} === "2 new videos"`);
    });
    await on(COMPUTER, "/", "new", async (page) => {
      await page.run(`${BUTTON}.focus()`);
      await page.key(" ");
      await page.until(`${STATUS} === "2 new videos"`);
    });
  });

  test("what the server found by itself before the press comes in as well", () => on(COMPUTER, "/films", "nothing", async (page, { order }) => {
    await order({ add: 3001 });
    await press(page);
    await page.until(`${STATUS} === "Up to date now"`);
    assert.equal((await page.run(LINKS("grid")))[0], "/film/3001");
  }));

  test("the header shows the new words of its film, whether it has the focus or not", async () => {
    const header = `["title", "text"].map((name) => document.querySelector(".spot-" + name).textContent)`;
    for (const screen of [TV, COMPUTER]) { // without keys nothing has the focus, and the first film stands on top
      await on(screen, "/", "nothing", async (page, { order }) => {
        await page.until(`(${header})[0] === "Harbour Lights"`);
        await order({ film: { id: "0", title: "The Harbour", text: "Another story." } });
        await press(page);
        await page.until(`${STATUS} === "Up to date now"`);
        assert.deepEqual(await page.run(header), ["The Harbour", "Another story."]);
      });
    }
  });

  test("a description that goes is gone, and the next look finds nothing new", () => on(TV, "/", "nothing", async (page, { order }) => {
    await order({ film: { id: "0", text: "" } });
    await press(page);
    await page.until(`${STATUS} === "Up to date now"`);
    await press(page);
    await page.until(`!["Refreshing…", "Up to date now"].includes(${STATUS})`);
    assert.equal(await page.run(STATUS), "Nothing new");
    await page.keys("ArrowRight", "ArrowLeft");
    await page.until(`document.querySelector(".spot-title").textContent === "Harbour Lights"`);
    assert.equal(await page.run(`document.querySelector(".spot-text").textContent`), "");
  }));

  test("when no answer comes, a press after 5 seconds asks again", () => on(TV, "/", "new", async (page, { order, seen }) => {
    await order({ deaf: 1 }); // as when the TV slept or the server lost its power
    const pressAfter = async (ms, asked) => {
      await page.run(`jump(${ms})`);
      await press(page);
      await sleep(200);
      assert.deepEqual([(await seen()).refreshes, await page.run(LABEL)], [asked, "Refreshing…"]);
    };
    await pressAfter(0, 1);
    await pressAfter(300, 1);
    await pressAfter(4500, 1);
    await page.run("jump(300)");
    await press(page);
    await page.until(`${STATUS} === "2 new videos"`);
    assert.equal((await seen()).refreshes, 2);
  }, { clock: true }));

  test("an empty library shows its first videos", () => on(TV, "/", "new", async (page) => {
    assert.match(await page.run("document.body.innerText"), /No videos yet/);
    await press(page);
    await page.until(`${STATUS} === "2 new videos"`);
    await page.until(`document.querySelectorAll(".tile").length > 0`);
  }, { played: [], order: { empty: true } }));

  test("without the script it is a form that comes back to the page", () => on(COMPUTER, "/", "new", async (page, { seen }) => {
    await page.delayScript(60000);
    await page.run(`location.href = "/films"; 0`);
    await page.until(`location.pathname === "/films" && ${BUTTON}`);
    await page.click(...await page.run(`(() => { const box = ${BUTTON}.getBoundingClientRect(); return [box.left + box.width / 2, box.top + box.height / 2]; })()`));
    await page.until(`location.pathname === "/films" && ${LINKS("grid")}[0] === "/film/3001"`);
    assert.equal((await seen()).looks, 1);
  }));

  test("back on a page that was left while it refreshed, the button is ready", () => on(TV, "/", "new", async (page) => {
    await press(page);
    await page.until(`${LABEL} === "Refreshing…"`);
    await page.key("Enter");
    await page.until(`location.pathname.startsWith("/film/") && document.readyState === "complete"`);
    await page.run("history.back()");
    await page.until(`location.pathname === "/" && document.readyState === "complete"`);
    assert.deepEqual(await page.run(`[${LABEL}, ${STATUS}]`), ["Refresh library", ""]);
  }, SLOW));
});
