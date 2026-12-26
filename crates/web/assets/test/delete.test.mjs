// Deleting: the question must never be answered by a slip. The browser keeps left pages in memory here. Run with
//   node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { sleep } from "./browser.mjs";
import { COMPUTER, PHONE, PHONE_ON_ITS_SIDE, SMALL_PHONE, TV, stage } from "./stage.mjs";

const FOCUS = "document.activeElement.innerText.trim()";
const NAMED = (name) => `[...document.querySelectorAll("a, button")].find((control) => control.getClientRects().length && control.innerText.trim() === "${name}")`;
const DELETE = `document.querySelector(".button--danger")`;
const READY = `${DELETE}.type === "submit" && ${DELETE}.ariaDisabled !== "true"`;
const QUESTION = "/delete?item=0";
const SENT = "item=0"; // what the server is then told to delete
const SEASON = "/delete?series=s1&season=2";
const WHERE = "location.pathname + location.search";

let set;
before(async () => { set = await stage({ memory: true }); });
after(() => set?.close());

/** Runs the steps on a fresh page, and then checks what was deleted. */
const on = (screen, path, steps, deleted = []) => set.on(screen, path, async (page, server) => {
  page.middle = (name) => page.run(`(() => { const box = ${NAMED(name)}.getBoundingClientRect();
    return [box.left + box.width / 2, box.top + box.height / 2]; })()`);
  page.ready = async () => {
    await page.pass(1100);
    assert.ok(await page.run(READY), "Delete didn't come on after a second");
  };
  await steps(page, server);
  await sleep(200);
  const seen = await server.seen();
  assert.deepEqual([seen.deleted, seen.refused], [deleted, 0]);
}, { clock: true });

const at = (page, path, more = "true") => page.until(`${WHERE} === "${path}" && document.readyState === "complete" && ${more}`);

/** Away from the question and back to the very same page, which the browser kept. */
async function awayAndBack(page, leave = "history.back()", back = "history.forward()") {
  const path = await page.run(WHERE);
  await page.run("window.kept = true");
  await page.run(leave);
  await page.until(`${WHERE} !== "${path}" && document.readyState === "complete"`);
  await page.run(back);
  await page.until(`${WHERE} === "${path}"`);
  assert.equal(await page.run("window.kept"), true, "the page was loaded again, so this shows nothing");
}

// Several at a time: each has a page, a server and a clock of its own, and mostly waits.
describe("deleting", { concurrency: 3 }, () => {
  test("however long the names of what goes along are, Keep and Delete are on the first screen", async () => {
    for (const screen of [TV, PHONE, SMALL_PHONE]) {
      await on(screen, SEASON, async (page) => {
        const [names, lowest, width] = await page.run(`[document.querySelectorAll(".along li").length,
          document.getElementById("actions").getBoundingClientRect().bottom, document.documentElement.scrollWidth]`);
        assert.equal(names, 4, "three, and how many more");
        assert.ok(lowest < screen.height && width <= screen.width, `${lowest} of ${screen.height}, ${width} wide`);
      });
    }
  });

  test("the question starts on Keep, and a press on Delete sends what was shown, once", async () => {
    await on(TV, "/film/0", async (page, { order }) => {
      await page.keys("ArrowRight", "Enter");
      await at(page, QUESTION, `${FOCUS} === "Keep"`);
      await page.key("Enter");
      await at(page, "/film/0", `${FOCUS} === "Delete"`);
      await page.key("Enter");
      await at(page, QUESTION, `${FOCUS} === "Keep"`);
      await page.keys("ArrowRight", "Enter");
      assert.equal(await page.run(FOCUS), "Delete", "it can be reached while it is off");
      await page.ready();
      await order({ answer: 1000 });
      // Noted in the page itself, since the browser may not answer while the form is on its way.
      await page.run(`addEventListener("submit", () => setTimeout(() => sessionStorage.setItem("meanwhile", ${FOCUS}), 200))`);
      await page.keys("Enter", "Enter", "Enter");
      await at(page, "/films");
      assert.equal(await page.run(`sessionStorage.getItem("meanwhile")`), "Deleting…");
    }, [SENT]);
    await on(TV, QUESTION, async (page) => {
      await page.key("ArrowRight");
      await page.ready();
      await page.key(" ");
      await at(page, "/films");
    }, [SENT]);
    await on(PHONE, QUESTION, async (page) => {
      await page.tap(...await page.middle("Delete"));
      await page.ready();
      await page.tap(...await page.middle("Delete"));
      await at(page, "/films");
    }, [SENT]);
    await on(COMPUTER, QUESTION, async (page) => {
      await page.click(...await page.middle("Delete"));
      await page.ready();
      await page.click(...await page.middle("Delete"));
      await at(page, "/films");
    }, [SENT]);
  });

  test("a press before the first picture moves the focus, and it stays there", () => on(TV, "/film/0", async (page) => {
    await page.call("Page.addScriptToEvaluateOnNewDocument", { source:
      "window.requestAnimationFrame = ((real) => (draw) => setTimeout(() => real(draw), 300))(window.requestAnimationFrame)" });
    await page.run(`setTimeout(() => { location.href = "${QUESTION}"; })`);
    await page.until(`${WHERE} === "${QUESTION}" && ${FOCUS} === "Keep"`);
    await page.run(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))`);
    await page.run("new Promise((drawn) => requestAnimationFrame(() => requestAnimationFrame(drawn))).then(() => 0)");
    assert.equal(await page.run(FOCUS), "Delete");
    assert.equal(await page.run(READY), false);
  }));

  test("Delete is off for a second after the question can be seen", () => set.on(TV, QUESTION, async (page) => {
    const opened = await page.run(`new Promise((done) => { const look = () => ${READY} ? done(performance.now()) : requestAnimationFrame(look); look(); })`);
    assert.ok(opened > 1000, `on after ${opened} ms`);
  }));

  test("fast presses from the page before never run through the question", async () => {
    for (const [path, first] of [["/film/0", ["ArrowRight"]], ["/series/s1", ["ArrowUp", "ArrowUp", "ArrowUp", "ArrowRight"]]]) {
      for (const wait of [0, 60, 300]) {
        await on(TV, path, async (page) => {
          await page.keys(...first);
          assert.equal((await page.look()).text, "Delete");
          for (let i = 0; i < 4; i++) {
            await page.key("Enter");
            if (wait) await page.pass(wait);
          }
          await sleep(300);
        });
      }
    }
  });

  test("a double tap on a film's Delete reaches nothing, however late the script", async () => {
    for (const [screen, path] of [[PHONE, "/film/0"], [SMALL_PHONE, "/film/6"], [PHONE_ON_ITS_SIDE, "/film/0"]]) {
      for (const script of [0, 600]) {
        await on(screen, path, async (page) => {
          const spot = await page.middle("Delete");
          if (script) await page.delayScript(script);
          await page.tap(...spot);
          await sleep(300);
          await page.tap(...spot);
          await sleep(script + 200);
        });
      }
    }
  });

  const PACES = [250, 400, 700, 950];

  test("tapping on where a film's Delete was never deletes", async () => {
    for (const [screen, path] of [[PHONE, "/film/0"], [SMALL_PHONE, "/film/6"], [PHONE_ON_ITS_SIDE, "/film/0"]]) {
      await Promise.all(PACES.map((pace) => on(screen, path, async (page, { seen }) => {
        const spot = await page.middle("Delete");
        for (let i = 0; i < 12; i++) {
          await page.tap(...spot);
          await page.pass(pace);
        }
        assert.deepEqual((await seen()).deleted, [], `every ${pace} ms at ${screen.width}x${screen.height}`);
      })));
    }
  });

  test("pressing OK on and on never deletes, one press a second later does", () => Promise.all(PACES.map((pace) =>
    on(TV, QUESTION, async (page, { seen }) => {
      await page.key("ArrowRight");
      for (let i = 0; i < 12; i++) {
        await page.key("Enter");
        await page.pass(pace);
      }
      assert.deepEqual((await seen()).deleted, [], `every ${pace} ms`);
      await page.ready();
      await page.key("Enter");
      await at(page, "/films");
    }, [SENT]))));

  test("a click without a press, as some screen readers send it, counts only once Delete is on", () => on(TV, QUESTION, async (page) => {
    for (let i = 0; i < 6; i++) {
      await page.run(`${DELETE}.click()`);
      await page.pass(100);
    }
    await page.pass(500);
    assert.ok(await page.run(READY), "early clicks held it back");
    assert.equal(await page.run(WHERE), QUESTION);
    await page.run(`${DELETE}.click()`);
    await at(page, "/films");
  }, [SENT]));

  test("turning the phone starts the second anew", () => on(PHONE, QUESTION, async (page) => {
    await page.ready();
    await page.call("Emulation.setDeviceMetricsOverride", { width: 844, height: 390, deviceScaleFactor: 2, mobile: true });
    await page.until(`innerWidth === 844 && !(${READY})`);
    await page.ready();
  }));

  test("without the script nothing can be deleted", async () => {
    for (const screen of [PHONE, COMPUTER]) {
      await on(screen, "/film/0", async (page) => {
        await page.delayScript(4000);
        await page.run(`location.href = "${QUESTION}"; 0`);
        await page.until(`${WHERE} === "${QUESTION}" && ${DELETE}`);
        const spot = await page.middle("Delete");
        if (screen.touch) await page.tap(...spot);
        else {
          await page.click(...spot);
          await page.run(`${DELETE}.focus()`);
          await page.keys("Enter", " ");
        }
        await sleep(300);
        assert.equal(await page.run(WHERE), QUESTION);
      });
    }
  });

  test("a key or finger already down when Delete comes on doesn't count, a fresh press does", async () => {
    for (const key of ["Enter", " "]) {
      await on(TV, QUESTION, async (page) => {
        await page.key("ArrowRight");
        await page.pass(300);
        await page.key(key, { release: false });
        for (let i = 0; i < 15; i++) {
          await page.pass(100);
          await page.key(key, { repeat: true, release: false });
        }
        assert.ok(await page.run(READY));
        await page.key(key, { repeat: true });
        await sleep(200);
        assert.equal(await page.run(FOCUS), "Delete");
        await page.key(key);
        await at(page, "/films");
      }, [SENT]);
    }
    await on(PHONE, QUESTION, async (page) => {
      const spot = await page.middle("Delete");
      await page.pass(300);
      await page.touch(...spot);
      await page.ready();
      await page.letGo();
      await sleep(300);
      assert.equal(await page.run(FOCUS + " !== 'Deleting…'"), true);
    });
    await on(COMPUTER, QUESTION, async (page) => {
      const [x, y] = await page.middle("Delete");
      const mouse = (type) => page.call("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
      await mouse("mouseMoved");
      await mouse("mousePressed");
      await page.ready();
      await mouse("mouseReleased");
    });
  });

  test("a question the browser kept in memory starts over, on Keep", async () => {
    await on(TV, "/film/0", async (page) => {
      await page.keepQuestions();
      await page.keys("ArrowRight", "Enter");
      await at(page, QUESTION, `${FOCUS} === "Keep"`);
      await page.key("ArrowRight");
      await page.ready();
      await awayAndBack(page);
      assert.equal(await page.run(FOCUS), "Keep");
      assert.equal(await page.run(READY), false);
      await page.key("Enter");
      await at(page, "/film/0");
    });
    await on(PHONE, "/film/0", async (page) => {
      await page.keepQuestions();
      await page.tap(...await page.middle("Delete"));
      await at(page, QUESTION);
      await page.ready();
      const spot = await page.middle("Delete");
      await awayAndBack(page);
      await page.tap(...spot);
      await sleep(100);
      assert.equal(await page.run(WHERE), QUESTION);
      await page.ready();
      await page.tap(...spot);
      await at(page, "/films");
    }, [SENT]);
  });

  test("Back from what couldn't be deleted shows the question, not one more deletion", () => on(TV, SEASON, async (page, { order }) => {
    await order({ refuses: true });
    await page.key("ArrowRight");
    await page.ready();
    await page.run("window.kept = true");
    await page.key("Enter");
    await at(page, "/delete/left?series=s1&season=2", `${FOCUS} === "Try again"`);
    await page.run("history.back()");
    await at(page, SEASON);
    assert.equal(await page.run("window.kept"), true);
    assert.deepEqual(await page.run(`[${FOCUS}, ${DELETE}.innerText.trim(), ${READY}]`), ["Keep", "Delete", false]);
    await page.key("Enter");
    await sleep(300);
  }, ["series=s1&season=2"]));

  test("a question swapped or changed in place starts over, on Keep", () => on(TV, QUESTION, async (page) => {
    await page.key("ArrowRight");
    for (const swap of [
      `document.querySelector("main").outerHTML = document.querySelector("main").outerHTML`,
      `${DELETE}.outerHTML = ${DELETE}.outerHTML`,
      `document.querySelector(".amount").textContent = "9 episodes"`,
      `document.querySelector(".amount").firstChild.data = "9 episodes"`,
      `document.querySelector("[name=shown]").setAttribute("value", "other")`,
    ]) {
      await page.ready();
      assert.equal(await page.run(FOCUS), "Delete");
      await page.run(`${swap}; 0`);
      assert.deepEqual(await page.run(`[${FOCUS}, ${READY}]`), ["Keep", false], swap);
      await page.keys("ArrowRight", "Enter");
    }
  }));

  test("after a hidden tab or a sleeping screen the question starts over, on Keep", async () => {
    // Made up in the page: a browser without a window hides no tab, and no test can put the screen to sleep.
    const hide = (state) => `Object.defineProperty(document, "visibilityState", { value: "${state}", configurable: true });
      document.dispatchEvent(new Event("visibilitychange")); 0`;
    for (const asleep of [
      async (page) => {
        await page.run(hide("hidden"));
        await page.pass(1500);
        assert.equal(await page.run(READY), false, "on while hidden");
        await page.run(hide("visible"));
      },
      (page) => page.run("jump(1500)"),
    ]) {
      await on(TV, QUESTION, async (page) => {
        await page.key("ArrowRight");
        await page.ready();
        await asleep(page);
        await page.run("new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))");
        assert.deepEqual(await page.run(`[${FOCUS}, ${READY}]`), ["Keep", false]);
        await page.ready();
      });
    }
  });

  test("while the server doesn't answer, there is a way out, and nothing is sent twice", async () => {
    for (const [path, name, leave, end] of [
      [QUESTION, "Back to Films", ["ArrowRight", "Enter"], "/films"],
      [SEASON, "Back to the series", ["ArrowRight", "Enter"], "/series/s1"],
      [SEASON, "Back to the series", ["Escape"], "/series/s1"],
    ]) {
      await on(TV, path, async (page, { order }) => {
        await order({ answer: 60000 });
        await page.key("ArrowRight");
        await page.ready();
        await page.run(`addEventListener("submit", () => setTimeout(() => { window.stop(); window.stopped = true; }, 200)); 0`); // as after a time-out
        await page.key("Enter");
        await page.until("window.stopped");
        await page.pass(1500);
        assert.deepEqual(await page.run(`[${FOCUS}, ${NAMED("Keep")} === undefined, ${NAMED(name)} !== undefined]`), ["Deleting…", true, true]);
        await page.keys("Enter", " ", "ArrowLeft");
        assert.equal(await page.run(FOCUS), "Deleting…");
        await page.keys(...leave);
        await at(page, end);
      }, [path.split("?")[1]]);
    }
  });

  test("of a series, the first season is offered first and everything last", () => on(TV, "/series/s1/delete", async (page) => {
    assert.match(await page.run(FOCUS), /^Season 1/);
    assert.match(await page.run(`[...document.querySelectorAll(".entry")].pop().innerText`), /^The whole series/);
  }));
});
