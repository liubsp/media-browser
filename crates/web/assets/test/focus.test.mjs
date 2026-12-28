// How the interface moves, tried in a real browser with a remote's keys, touch and a mouse. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { sleep } from "./browser.mjs";
import { serve } from "./pages.mjs";
import { COMPUTER, LOOK, PHONE, PLAYED_EPISODE, SCREENS, SMALL_PHONE, TABLET, TV, WATCH, remember, stage } from "./stage.mjs";

let set;
before(async () => { set = await stage(); });
after(() => set?.close());
const on = (...step) => set.on(...step);

test("a page opens with the focus on its first tile, in sight, with its details on top", () => on(TV, "/", async (page) => {
  const { row, at, seen } = await page.look();
  assert.deepEqual([row, at], ["played", 0]);
  assert.ok(seen > 0.99);
  await page.keys("ArrowRight");
  await page.until(`document.querySelector(".spot-title").textContent === document.activeElement.querySelector(".tile-title").textContent`);
}));

test("moving along a row keeps the tile and its neighbour in sight, and stops at the ends", () => on(TV, "/", async (page) => {
  for (const key of ["ArrowRight", "ArrowLeft"]) {
    for (let step = 1; step <= 8; step++) {
      await page.key(key);
      const { at, seen } = await page.look();
      assert.equal(at, key === "ArrowRight" ? step : 8 - step);
      assert.ok(seen > 0.99, `tile ${at} is cut off`);
      const neighbour = await page.run(`(() => {
        const next = document.activeElement.${key === "ArrowRight" ? "nextElementSibling" : "previousElementSibling"};
        const box = next && next.getBoundingClientRect();
        return !next || Math.min(box.right, innerWidth) - Math.max(box.left, 0) > box.width * 0.3;
      })()`);
      assert.ok(neighbour, `nothing shows beside tile ${at}`);
    }
    await page.key(key);
    const { row, at } = await page.look();
    assert.deepEqual([row, at], ["played", key === "ArrowRight" ? 8 : 0]);
  }
}));

test("up and down find the nearest tile, then the place each row had", () => on(TV, "/", async (page) => {
  const middle = `(({ left, right }) => (left + right) / 2)(document.activeElement.getBoundingClientRect())`;
  await page.keys("ArrowRight");
  const above = await page.look();
  const middleAbove = await page.run(middle);
  await page.key("ArrowDown");
  const below = await page.look();
  assert.equal(below.row, "films");
  assert.ok(Math.abs(await page.run(middle) - middleAbove) < 85, "half a tile and its gap");
  for (let i = 0; i < 6; i++) await page.key("ArrowRight");
  assert.ok((await page.look()).left > above.left + 200, "too near to tell the nearest tile from the remembered one");
  const moved = await page.look();
  await page.key("ArrowUp");
  assert.equal((await page.look()).link, above.link);
  await page.key("ArrowDown");
  const back = await page.look();
  assert.deepEqual([back.link, back.left], [moved.link, moved.left]);
}));

test("every row can be reached and left again, the menu and a row of one tile included", () => on(TV, "/", async (page) => {
  const rows = [];
  for (let i = 0; i < 4; i++) {
    const { row, seen } = await page.look();
    assert.ok(seen > 0.99, `${row} is cut off`);
    rows.push(row);
    await page.key("ArrowDown");
  }
  assert.deepEqual(rows, ["played", "films", "series", "series"]);
  for (let i = 0; i < 3; i++) await page.key("ArrowUp");
  const { row, text, seen, scroll } = await page.look();
  assert.deepEqual([row, text, seen, scroll], ["menu", "Home", 1, 0]);
  await page.key("ArrowRight");
  assert.equal((await page.look()).text, "Films");
}, { played: ["3"] }));

test("OK opens a film with Play in focus; OK still held doesn't press it; going back finds the tile", () => on(TV, "/films", async (page) => {
  await page.keys("ArrowDown", "ArrowDown", "ArrowRight", "ArrowRight");
  await page.still();
  const left = await page.look();
  for (const back of ["history.back()", "Escape"]) {
    await page.key("Enter", { release: false });
    await page.until(`location.pathname === "${left.link}" && document.readyState === "complete"`);
    assert.equal((await page.look()).text, "Play");
    await page.key("Enter", { repeat: true, release: false });
    await sleep(150);
    assert.equal(await page.run("location.pathname"), left.link);
    if (back === "Escape") await page.key("Escape");
    else await page.run(back);
    await page.until(`location.pathname === "/films" && document.readyState === "complete"`);
    assert.deepEqual(await page.look(), left);
  }
  await page.key("ArrowLeft");
  await page.key("Enter");
  await page.until(`document.activeElement.textContent === "Play"`);
  await page.key("Enter");
  await page.until("performance.getEntriesByType('resource').some(({ name }) => name.includes('/play/'))");
}));

test("a grid moves by lines and reaches a short last line", () => on(TV, "/films", async (page) => {
  await page.key("ArrowDown");
  const { at: line } = await page.look();
  await page.key("ArrowLeft");
  assert.equal((await page.look()).at, line, "a line begins there");
  for (let i = 1; i < line; i++) await page.key("ArrowRight");
  assert.equal((await page.look()).at, 2 * line - 1);
  await page.key("ArrowRight");
  assert.equal((await page.look()).at, 2 * line - 1);
  await page.keys("ArrowDown", "ArrowDown", "ArrowDown");
  const deep = await page.look();
  await page.key("Enter");
  await page.until(`location.pathname === "${deep.link}" && document.readyState === "complete"`);
  await page.run("history.back()");
  await page.until(`location.pathname === "/films" && document.readyState === "complete"`);
  assert.deepEqual(await page.look(), deep);
  for (let i = 0; i < 40; i++) await page.key("ArrowDown");
  const final = await page.look();
  assert.equal(final.at, 199);
  assert.ok(final.seen > 0.99);
}));

test("artwork that is missing leaves the film's name, not a broken picture", () => on(PHONE, "/", async (page) => {
  await page.until(`[...document.querySelectorAll("#played img")].filter((image) => image.complete)
    .every((image) => getComputedStyle(image).visibility === "hidden")`);
}));

test("the way up and Escape go where the link says, whatever page came before", () => on(TV, "/", async (page, { address }) => {
  await page.key("Enter");
  await page.until(`document.activeElement.textContent === "Play"`);
  await page.key("Escape");
  await page.until(`location.pathname === "/films" && document.readyState === "complete"`);
  await page.key("Enter");
  await page.until(`document.activeElement.textContent === "Play"`);
  await page.keys("ArrowRight", "Enter"); // a page below, and back up again
  await page.until(`document.activeElement.innerText === "Keep"`);
  await page.run(`location.href = "${address}/film/0"`);
  await page.until(`document.activeElement.textContent === "Play"`);
  await page.key("Escape");
  await page.until(`location.pathname === "/films"`);
}));

test("a held arrow moves at a steady pace, keeps the whole tile in sight and stops when let go", async () => {
  for (const [path, there, back, line] of [["/films", "ArrowDown", "ArrowUp", 6], ["/", "ArrowRight", "ArrowLeft", 1]]) {
    await on(TV, path, async (page) => {
      if (path === "/") await page.key("ArrowDown");
      for (const key of [there, back]) {
        const { at: from } = await page.look();
        await page.key(key, { release: false });
        await page.still(); // a remote starts repeating only after about half a second
        await page.run(WATCH);
        const start = Date.now();
        while (Date.now() - start < 1300) {
          await page.key(key, { repeat: true, release: false });
          await sleep(30);
        }
        const shares = await page.run("stopWatching()");
        const { at } = await page.run(LOOK);
        const pace = (Math.abs(at - from) / line - 1) / ((Date.now() - start) / 1000);
        assert.ok(pace > 3 && pace < 10, `${pace} steps a second with ${key}`);
        assert.ok(shares.length > 20);
        assert.ok(Math.min(...shares) > 0.99, `${key}: ${shares.filter((share) => share <= 0.99).length} of ${shares.length} frames cut it off`);
        await page.key(key, { repeat: true });
        await sleep(200);
        assert.ok(Math.abs((await page.look()).at - at) <= line);
      }
    });
  }
});

test("a single step glides, and never starts out of sight; with reduced motion it is there at once", async () => {
  for (const reduced of [false, true]) {
    await on(TV, "/films", async (page) => {
      if (reduced) {
        await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
      }
      await page.keys("ArrowDown", "ArrowDown");
      await page.still();
      for (const key of ["ArrowDown", "ArrowUp"]) {
        await page.run(WATCH);
        const tops = await page.run(`new Promise((done) => {
          const tops = [scrollY];
          addEventListener("keydown", () => {
            const look = () => { tops.push(scrollY); tops.length > 60 ? done([...new Set(tops)]) : requestAnimationFrame(look); };
            requestAnimationFrame(look);
          }, { once: true });
          window.ready = true;
        })`.replace("new Promise", "window.tops = new Promise") + "; 0").then(() => page.key(key)).then(() => page.run("window.tops"));
        assert.ok(reduced ? tops.length === 2 : tops.length > 5, `${tops.length} positions, reduced motion ${reduced}`);
        assert.ok(Math.min(...await page.run("stopWatching()")) > (reduced ? 0.99 : 0.4));
      }
    });
  }
});

test("quick presses end where slow ones do", async () => {
  const ends = [];
  for (const wait of [false, true]) {
    await on(TV, "/", async (page) => {
      for (let i = 0; i < 5; i++) {
        await page.key("ArrowRight");
        if (wait) await page.still();
      }
      await page.key("ArrowDown");
      ends.push((await page.look()).link);
    });
  }
  assert.equal(ends[0], ends[1]);
});

test("after scrolling by wheel, an arrow starts from what is in view", () => on(COMPUTER, "/films", async (page) => {
  await page.keys("ArrowRight", "ArrowRight");
  await page.call("Input.dispatchMouseEvent", { type: "mouseWheel", x: 5, y: 500, deltaX: 0, deltaY: 2600 });
  await page.still();
  const scrolled = await page.run("scrollY");
  assert.ok(scrolled > 1500);
  await page.key("ArrowDown");
  const { seen, scroll } = await page.look();
  assert.ok(seen > 0.99);
  assert.ok(Math.abs(scroll - scrolled) < 600, `from ${scrolled} to ${scroll}`);
}));

test("content added above doesn't bring back the end of an old glide", () => on(TV, "/films", async (page) => {
  for (let i = 0; i < 12; i++) await page.key("ArrowDown");
  const { at } = await page.look();
  await page.run(`(() => { const added = document.createElement("div"); added.style.height = "700px"; document.querySelector("main").prepend(added); })()`);
  await page.still();
  await page.key("ArrowRight");
  assert.equal((await page.look()).at, at + 1);
}));

test("content that is swapped or removed never takes the focus with it", () => on(TV, "/", async (page) => {
  await page.key("ArrowDown");
  for (let i = 0; i < 6; i++) await page.key("ArrowRight");
  await page.key("ArrowLeft");
  const { link, at, ...before } = await page.look();
  await page.run(`(() => { const row = document.getElementById("films"); row.outerHTML = row.outerHTML; })()`);
  assert.deepEqual(await page.look(), { link, at, ...before }, "the same tile in the same place");
  await page.run("document.activeElement.remove()");
  const next = await page.look();
  assert.deepEqual([next.row, next.at], ["films", at]);
  assert.notEqual(next.link, link);
  await page.run(`document.getElementById("films").remove()`);
  assert.equal((await page.look()).tag, "A");
  await page.run(`document.querySelector("main").innerHTML = ""`);
  assert.equal((await page.look()).row, "menu");
}));

test("focus moves on when its control is disabled or hidden", () => on(TV, "/more", async (page) => {
  const focus = async () => (await page.look()).text;
  await page.keys("ArrowDown", "ArrowDown");
  assert.equal(await focus(), "Just Player");
  for (const [away, back] of [
    ["window.was.disabled = true", "window.was.disabled = false"],
    ["window.was.hidden = true", "window.was.hidden = false"],
    ["window.was.style.display = 'none'", "window.was.style.display = ''"],
  ]) {
    await page.run("window.was = document.activeElement");
    await page.run(away);
    await page.until(`document.activeElement.textContent === "VLC"`, 1000);
    await page.run(back);
    await page.key("ArrowLeft");
    assert.equal(await focus(), "Just Player");
  }
  await page.run(`for (const id of ["change", "player"]) document.getElementById(id).hidden = true`);
  await page.until(`document.activeElement.id === "folders"`, 1000);
  await page.open((await page.run("location.origin")) + "/");
  await page.keys("ArrowDown", "ArrowDown");
  await page.run(`document.getElementById("films").hidden = true`);
  await page.until(`["played", "series"].includes(document.activeElement.closest("[data-row]")?.id)`, 1000);
}));

test("a description is there in full: below Play, and longer than the screen too", async () => {
  await on(TV, "/film/9", async (page) => {
    assert.deepEqual((({ text, seen, scroll }) => [text, seen, scroll])(await page.look()), ["Play", 1, 0]);
    await page.key("ArrowDown");
    await page.still();
    assert.equal(await page.run("document.activeElement.id"), "about");
    const seen = [];
    for (let i = 0; i < 20 && (await page.run("document.activeElement.id")) === "about"; i++) {
      seen.push(await page.run(`(() => { const box = document.activeElement.getBoundingClientRect(); return [-box.top, innerHeight - box.top, box.height]; })()`));
      await page.key("ArrowDown");
      await page.still();
    }
    seen.reduce((end, [from, to]) => {
      assert.ok(from <= end, "part of the text was skipped");
      return to;
    }, 0);
    assert.ok(seen.at(-1)[1] >= seen[0][2], "the end of the text was never in view");
    assert.equal(await page.run("document.activeElement.id"), "facts");
  });
  for (const screen of [TV, PHONE, COMPUTER]) {
    for (const path of ["/film/0", "/film/7", "/series/s1"]) {
      await on(screen, path, async (page) => {
        assert.ok(await page.run(`(() => { const text = document.getElementById("about");
          return text.scrollHeight <= text.clientHeight + 1 && getComputedStyle(text).webkitLineClamp === "none"; })()`));
      });
    }
  }
});

test("a series opens at the last opened episode", () => on(TV, "/series/s1", async (page) => {
  const { row, at, seen } = await page.look();
  assert.deepEqual([row, at], ["season-2", 4]);
  assert.ok(seen > 0.99);
  await page.keys("ArrowUp", "ArrowUp");
  assert.equal(await page.run("document.activeElement.id"), "about");
  await page.key("ArrowUp");
  assert.equal((await page.look()).row, "bar");
}, { played: PLAYED_EPISODE }));

test("the top of a series tells of the series, whichever episode is chosen", async () => {
  for (const screen of [TV, COMPUTER]) {
    await on(screen, "/series/s1", async (page) => {
      const top = `document.querySelector(".spot").innerText`;
      const text = await page.run(top);
      assert.match(text, /^Harbour Lights\s+20\d\d · 3 seasons · .*★/);
      const looks = [];
      for (const key of ["ArrowRight", "ArrowDown", "ArrowRight", "ArrowUp"]) {
        await page.key(key);
        looks.push((await page.look()).link);
        await new Promise((done) => setTimeout(done, 200)); // a tile's words come at once, and with a mouse after 80 ms
        assert.equal(await page.run(top), text);
      }
      assert.ok(looks.every((link) => link.startsWith("/episode/")), looks.join());
      const [x, y] = await page.run(`(() => { const box = document.activeElement.getBoundingClientRect(); return [box.left + 40, box.top + 40]; })()`);
      await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await new Promise((done) => setTimeout(done, 200));
      assert.equal(await page.run(top), text);
    }, { played: PLAYED_EPISODE });
  }
});

test("a series that was never played opens at its first episode", async () => {
  await on(TV, "/series/s1", async (page) => {
    assert.equal((await page.look()).link, "/episode/e11");
    await page.key("ArrowUp");
    assert.equal(await page.run("document.activeElement.id"), "about");
    await page.keys("ArrowDown", "Enter");
    await page.until(`location.pathname === "/episode/e11"`);
  }, { played: [] });
  // By touch one begins to read at the top; only what was played before is scrolled to.
  await on(PHONE, "/series/s1", async (page) => assert.equal((await page.look()).scroll, 0), { played: [] });
  await on(PHONE, "/series/s1", async (page) => {
    await page.still();
    const [top, bottom, high] = await page.run(`(() => { const box = document.querySelector("[href='/episode/e35']").getBoundingClientRect();
      return [box.top, box.bottom, innerHeight]; })()`);
    assert.ok(top >= 0 && bottom <= high, `${top} to ${bottom} of ${high}`);
  }, { played: ["e35"] });
});

test("an episode is called an episode, and leads back to its series", () => on(TV, "/series/s1", async (page) => {
  const { link } = await page.look();
  await page.key("Enter");
  await page.until(`location.pathname === "${link}" && document.activeElement.textContent === "Play"`);
  assert.doesNotMatch(await page.run("document.body.innerText"), /film/i);
  await page.keys("ArrowRight", "ArrowRight", "Enter");
  await page.until(`document.activeElement.innerText === "Keep"`);
  assert.match(await page.run("document.body.innerText"), /Delete episode 5 of season 2 of Harbour Lights\?/);
  await page.key("Enter");
  await page.until(`location.pathname === "${link}" && document.readyState === "complete"`);
  await page.key("Escape");
  await page.until(`location.pathname === "/series/s1" && document.readyState === "complete"`);
  assert.equal((await page.look()).link, link);
}, { played: PLAYED_EPISODE }));

test("a video that can't be read yet says so, doesn't play, and never starts on Delete", () => on(TV, "/folders", async (page) => {
  await page.run(`[...document.querySelectorAll(".entry")].find((entry) => entry.innerText.includes("Can't be read yet")).focus()`);
  await page.key("Enter");
  await page.until(`location.pathname === "/video/v7" && document.readyState === "complete"`);
  assert.equal((await page.look()).text, "films");
  assert.deepEqual(await page.run(`[...document.querySelectorAll(".actions .button")].map((button) => button.innerText.trim())`), ["Delete"]);
  await page.keys("ArrowDown", "Enter");
  await page.until(`document.activeElement.innerText === "Keep"`);
}));

test("arrows leave a text field only at the ends of its text", () => on(TV, "/search?q=light", async (page) => {
  assert.equal((await page.look()).row, "found");
  await page.key("ArrowUp");
  assert.equal((await page.look()).tag, "INPUT");
  await page.run("document.activeElement.setSelectionRange(3, 3)");
  await page.key("ArrowRight");
  assert.equal(await page.run("document.activeElement.selectionStart"), 4);
  await page.keys("ArrowRight", "ArrowRight");
  assert.equal((await page.look()).text, "Search");
}));

test("on a phone one tap opens, a row swipes, and going back keeps both places", () => on(PHONE, "/", async (page) => {
  assert.equal(await page.run("document.activeElement.tagName"), "BODY");
  await page.swipeLeft(300, 380, 250);
  await page.still();
  const swiped = await page.run(`document.querySelector("#films [data-track]").scrollLeft`);
  assert.ok(swiped > 100);
  await page.tap(200, 340);
  await page.until(`location.pathname.startsWith("/film/") && document.readyState === "complete"`);
  await page.run("history.back()");
  await page.until(`location.pathname === "/" && document.readyState === "complete"`);
  assert.equal(await page.run(`document.querySelector("#films [data-track]").scrollLeft`), swiped);
}));

test("on a computer one click opens, and arrow keys start from what is in view", () => on(COMPUTER, "/", async (page) => {
  await page.run(`scrollTo(0, document.getElementById("films").offsetTop - 200)`);
  await page.key("ArrowRight");
  const { row, seen } = await page.look();
  assert.equal(row, "films");
  assert.ok(seen > 0.99);
  await page.run("scrollTo(0, 0)");
  await page.click(150, 320);
  await page.until(`location.pathname === "/film/0"`);
}));

test("a TV's keyboard on the screen changes nothing but the height", () => on(TV, "/films", async (page) => {
  await page.call("Emulation.setDeviceMetricsOverride", { width: 960, height: 300, deviceScaleFactor: 2, mobile: false });
  const { top } = await page.look();
  assert.equal(await page.run(`[...document.querySelectorAll(".tile")].findIndex((tile) => tile.getBoundingClientRect().top > ${top} + 5)`), 6);
  assert.equal(await page.run(`getComputedStyle(document.querySelector(".spot")).position`), "sticky");
}));

test("the focus ring is whole around every kind of tile, at every size", async () => {
  for (const screen of [...SCREENS.filter(({ touch }) => !touch), { width: 1800, height: 1000 }, { width: 3840, height: 2160 }]) {
    for (const path of ["/", "/films"]) {
      await on(screen, path, async (page) => {
        await page.keys("ArrowRight", ...(path === "/" ? ["ArrowDown", "ArrowDown"] : []));
        await sleep(300);
        const room = await page.run(`(() => { const tile = document.activeElement, art = tile.querySelector(".tile-art");
          const [a, b] = [art.getBoundingClientRect(), tile.getBoundingClientRect()];
          const ring = Math.max(...getComputedStyle(art).boxShadow.match(/[\\d.]+px/g).map(parseFloat)) * 1.035;
          return Math.min(a.top - b.top, a.left - b.left, b.right - a.right) - ring; })()`);
        assert.ok(room > -0.5, `${-room} px cut off on ${path} at ${screen.width} x ${screen.height}`);
      });
    }
  }
});

// The font a title gets depends on the device: the condensed ones of Android, Apple and Office, or a plain wide one.
test("titles and menus fit in every font they may get", async (t) => {
  const server = await serve({ tiles: 60 });
  t.after(() => server.close());
  for (const screen of [TV, PHONE, SMALL_PHONE, { ...PHONE, width: 600, height: 960 }, { ...PHONE, width: 820, height: 1180 }]) {
    const page = await set.browser.page(screen);
    await remember(page, server.address, ["0"]);
    for (const font of ["Avenir Next Condensed", "Arial Narrow", "Roboto", "Arial", "Verdana"]) {
      if (font === "Verdana" && screen.height > 900) continue; // no tablet has so wide a font
      for (const path of ["/", "/films", "/more", "/film/6", "/film/21", "/film/8", "/episode/e25", "/series/s1"]) {
        await page.open(server.address + path);
        await page.run(`document.documentElement.style.setProperty("--narrow", "${font}")`);
        if (font === "Verdana") await page.run(`document.documentElement.style.fontFamily = "Verdana"`);
        const cut = await page.run(`[...document.querySelectorAll(".video-title, .spot-title, .menu a, .menu, .tile-name, .button, .entry-name, .entry-note")]
          .filter((part) => part.clientWidth && part.scrollWidth > part.clientWidth + 1 && !part.closest(".video-art--wide"))
          .map((part) => part.className + ": " + part.textContent).slice(0, 3)`);
        assert.deepEqual(cut, [], `${path} in ${font} at ${screen.width}`);
      }
    }
    await page.close();
  }
});

test("the header shows long titles whole, in wide scripts too", () => on(TV, "/", async (page) => {
  for (const title of ["雪の灯台と最後の映写技師が見た長い冬の夜の静かな物語について", "The Longest Possible Title of a Restored Documentary About the Mountain Railway", "Salt"]) {
    await page.run(`(() => { const next = document.activeElement.nextElementSibling; next.querySelector(".tile-title").textContent = ${JSON.stringify(title)}; })()`);
    await page.key("ArrowRight");
    await page.until(`document.querySelector(".spot-title").textContent === ${JSON.stringify(title)}`);
    const { wide, high, long } = await page.run(`(() => { const line = document.querySelector(".spot-title");
      return { wide: line.scrollWidth - line.clientWidth, high: line.scrollHeight - line.clientHeight, long: line.closest(".spot").matches(".is-long") }; })()`);
    assert.ok(wide <= 0 && high <= 2, `${title}: ${wide} px too wide, ${high} px too high`);
    assert.equal(long, title !== "Salt");
  }
}));

test("nothing is wider than the screen or cut off in its tile, at any size", async (t) => {
  const server = await serve({ tiles: 200 });
  t.after(() => server.close());
  for (const screen of SCREENS) {
    const page = await set.browser.page(screen);
    await remember(page, server.address, ["0", "6", "e25"]);
    for (const path of ["/", "/films", "/film/0", "/film/6", "/film/40", "/series", "/series/s1", "/folders", "/folders/films/Harbour%20Lights%20(1961)",
      "/search?q=a", "/search?q=zzz", "/episode/e25", "/episode/e38", "/video/v7", "/series/s1/delete", "/delete?item=6", "/delete?item=e25",
      "/delete?item=v7", "/delete?series=s1&season=2", "/delete?series=s1", "/film/none", "/more"]) {
      await page.open(server.address + path);
      const wide = await page.run("document.documentElement.scrollWidth - innerWidth");
      assert.ok(wide <= 0, `${path} is ${wide} px too wide at ${screen.width} x ${screen.height}`);
      const cut = await page.run(`[...document.querySelectorAll(".tile-note, .entry-name, .tile-tags, .tile-time")].filter((part) => {
        const box = part.getBoundingClientRect(), frame = part.closest(".tile, .entry").getBoundingClientRect();
        return box.width && (box.bottom > frame.bottom + 1 || box.top < frame.top || box.left < frame.left || box.right > frame.right);
      }).map((part) => part.textContent).slice(0, 3)`);
      assert.deepEqual(cut, [], `${path} at ${screen.width} x ${screen.height}`);
    }
    await page.close();
  }
});
