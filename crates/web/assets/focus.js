// Movement with arrow keys, for a remote or a keyboard, on pages whose links and buttons also work without it.
// It works on any markup that carries these attributes:
//
//   data-row    on an element whose links and buttons stand in one line: a row of tiles, the menu, a button bar.
//               Up and down leave it; coming back finds the place it had.
//   data-track  on the element inside a row that scrolls sideways.
//   data-grid   on an element whose links wrap into lines, or stand below each other (a list). Coming back from beside
//               it finds the place it had. A link to `#id` leads to that element on the page.
//   data-start  on the link or button that has the focus when the page opens: Play, the last opened episode, the
//               first search result. Without it, that is the first one in <main>. Coming back to a page finds the
//               place it had instead, except with data-start="always": Keep, on the question before deleting.
//   data-danger on the button that deletes, one to a page. The server sends it switched off, as type="button" with
//               aria-disabled="true": without this script it does nothing, yet the focus can reach it. It comes on when
//               the question was in sight for a second, and goes off again, with the focus back on data-start, when the
//               page is left or hidden, the screen slept or turned, or anything on the page changed. A press that
//               begins too early doesn't count and starts the second anew. Once pressed, the form carries
//               data-sending until it is replaced.
//   data-up     on the link one level up; the first one in sight counts. Escape follows it too. When the page before is
//               the one it names, it goes back in the history, so that the place there is kept.
//   data-refresh  on the form with the button that has the disks looked at again. The script then sends it without
//               leaving the page, shows how it goes in the elements with data-says and in data-refresh itself (empty,
//               "busy" or "said"), and brings what is new into the page. See "Refresh" in style.css.
//   data-spot   on the header that shows the details of the focused tile, see style.css. It holds elements with the
//               classes spot-over, spot-title, spot-meta and spot-text; the server fills them for a page where no
//               tile has the focus. `data-over` is the line above the title while a tile has the focus. A title
//               that doesn't fit gets smaller type (the class is-long).
//   data-text   on a tile: its description, for that header.
//   data-screen="tv" on <html>: a television, for certain. Otherwise a screen without touch and mouse counts as one.
//
// Links and buttons outside a row or grid work too: each counts as a row of its own. So does text with tabindex="0",
// for reading: up and down first scroll through it where it is taller than the screen. Give rows and grids an `id`
// that stays the same, or their place is found by their number on the page. Content may be added, replaced and
// removed at any time; focus that is lost with it goes to the same link, else to the one now standing there.
//
// The script sets `data-input` on <html> to "keys", "mouse" or "touch", whichever was used last; the focus shows
// only with "keys". It runs on Chrome 91 and later, the WebView that Android 12 came with.

(() => {
  "use strict";

  const ITEMS = ["a[href]", "button:not([disabled])", "input:not([disabled]):not([type=hidden])",
    "select:not([disabled])", "textarea:not([disabled])", "summary", "[tabindex='0']"]
    .map((kind) => `${kind}:not([hidden])`).join();
  const ZONES = "[data-row],[data-grid]";
  const ARROWS = {
    ArrowLeft: { side: true, sign: -1 }, ArrowRight: { side: true, sign: 1 },
    ArrowUp: { side: false, sign: -1 }, ArrowDown: { side: false, sign: 1 },
  };
  const LATE = 1000; // ms for which the question must be in sight before Delete comes on
  const HOLD_STEP = 120; // ms between two steps while an arrow is held
  const SAFE = 0.05; // the part of the height that a TV may cut off at the top and the bottom

  const root = document.documentElement;
  const spot = document.querySelector("[data-spot]");
  const store = `place ${location.pathname}${location.search}`;
  const calm = matchMedia("(prefers-reduced-motion: reduce)");

  let zones = null; // rows, grids and lone links in page order; null after the page changed
  let shapes = new WeakMap(); // for each zone, its items and the length of its lines
  let last = null; // the item that had the focus last
  let lastZone = null; // the name of its zone
  let lastAt = 0; // the number of its zone
  let lastStep = 0; // when the focus last moved
  let holding = false; // whether an arrow is being held
  let glides = []; // where the scrolling that may still run will end; emptied when the page changes, as places move
  const places = new Map(); // for each zone's name, the place it had
  const tracks = new Map(); // for each row's name, its track and how far that is scrolled

  // What is on the page

  function allZones() {
    if (!zones) {
      const found = [...document.querySelectorAll(`${ZONES},${ITEMS}`)];
      zones = found.filter((element) => element.matches(ZONES) || !element.closest(ZONES));
    }
    return zones;
  }

  function shapeOf(zone) {
    let shape = shapes.get(zone);
    if (!shape) {
      const items = zone.matches(ZONES) ? [...zone.querySelectorAll(ITEMS)] : [zone];
      let line = items.length;
      if (zone.matches("[data-grid]") && line) {
        const top = items[0].getBoundingClientRect().top;
        const next = items.findIndex((item) => Math.abs(item.getBoundingClientRect().top - top) > 2);
        if (next > 0) line = next;
      }
      shape = { items, line };
      shapes.set(zone, shape);
    }
    return shape;
  }

  const zoneOf = (item) => item.closest(ZONES) || item;
  const nameOf = (zone) => zone.id || `zone ${allZones().indexOf(zone)}`;
  const named = (name) => allZones().find((zone) => nameOf(zone) === name);
  const keyOf = (item) => item.getAttribute("href") || item.id || item.name || "";
  const onPage = (item) => item && item.isConnected && item.matches(ITEMS) && item.getClientRects().length > 0;

  function forget() {
    zones = null;
    shapes = new WeakMap();
  }

  // Finding the next place

  function next(from, arrow) {
    const zone = zoneOf(from);
    const { items, line } = shapeOf(zone);
    const at = items.indexOf(from);
    if (arrow.side) {
      const to = at + arrow.sign;
      if (items[to] && Math.floor(to / line) === Math.floor(at / line)) return items[to];
    } else {
      const to = at + arrow.sign * line;
      if (items[to]) return items[to];
      const lastLine = Math.floor((items.length - 1) / line);
      if (arrow.sign > 0 && Math.floor(at / line) < lastLine) return items[items.length - 1];
    }
    return across(zone, from, arrow);
  }

  /** The place in the nearest zone on that side. */
  function across(zone, from, { side, sign }) {
    const all = allZones();
    const here = (side ? from : zone).getBoundingClientRect();
    // To the side a zone ends where its items do: its box may run on beneath what is fixed there.
    const end = (zone) => shapeOf(zone).items.slice(0, shapeOf(zone).line).pop().getBoundingClientRect().right;
    for (let i = all.indexOf(zone) + sign; all[i]; i += sign) {
      const there = all[i].getBoundingClientRect();
      if (!there.width || !shapeOf(all[i]).items.length) continue;
      const beside = there.top < here.bottom && there.bottom > here.top;
      const gap = side
        ? (sign > 0 ? there.left - here.right : here.left - end(all[i]))
        : (sign > 0 ? there.top - here.bottom : here.top - there.bottom);
      if (gap > -4 && (beside || !side)) return enter(all[i], from, { side, sign });
    }
    return null;
  }

  function enter(zone, from, { side, sign }) {
    const { items, line } = shapeOf(zone);
    let near = items;
    if (!zone.matches("[data-grid]")) {
      const known = recall(zone) || items.find((item) => item.matches("[data-start],[aria-current]"));
      if (known) return known;
    } else if (side) {
      const known = recall(zone);
      if (known) return known;
    } else {
      near = sign > 0 ? items.slice(0, line) : items.slice(Math.floor((items.length - 1) / line) * line);
    }
    const middle = (item) => {
      const box = item.getBoundingClientRect();
      return side ? box.top + box.height / 2 : box.left + box.width / 2;
    };
    const wanted = middle(from);
    const far = near.map((item) => Math.abs(middle(item) - wanted));
    return near[far.indexOf(Math.min(...far))];
  }

  /** The item at the place a zone had: the same link, else the one standing there now. */
  function recall(zone, place = places.get(nameOf(zone))) {
    if (!place) return null;
    const { items } = shapeOf(zone);
    if (items[place.index] && keyOf(items[place.index]) === place.key) return items[place.index];
    return items.find((item) => keyOf(item) === place.key) || items[Math.min(place.index, items.length - 1)] || null;
  }

  /** The first item of a zone that is in view. */
  function inView(zone) {
    const box = zone.getBoundingClientRect();
    const edge = edgeAbove(zone);
    if (!box.width || box.bottom <= edge || box.top >= innerHeight) return null;
    return shapeOf(zone).items.find((item) => {
      const { top, left: from, right, width } = item.getBoundingClientRect();
      return width && top >= edge - 4 && top < innerHeight && from >= 0 && right <= innerWidth;
    });
  }

  /** The place to begin: the first one on the page, or the first in view when the page was scrolled by hand. */
  function first() {
    const main = document.querySelector("main") || document.body;
    if (scrollY > 0) {
      for (const zone of allZones()) {
        const item = main.contains(zone) && inView(zone);
        if (item) return item;
      }
    }
    return [document.querySelector("[data-start]"), ...main.querySelectorAll(ITEMS)].find(onPage)
      || [...document.querySelectorAll(ITEMS)].find(onPage) || null;
  }

  /** The place nearest to the one that is gone: in its zone, else in the zones around it. */
  function nearby() {
    const all = allZones();
    const known = all.findIndex((zone) => nameOf(zone) === lastZone);
    const at = known < 0 ? Math.min(lastAt, all.length - 1) : known;
    for (let far = 0; far < all.length; far++) {
      for (const zone of [all[at + far], all[at - far]]) {
        const item = zone && [recall(zone), ...shapeOf(zone).items].find(onPage);
        if (item) return item;
      }
    }
    return null;
  }

  // Going there

  const stuck = () => (spot && getComputedStyle(spot).position === "sticky" ? spot.offsetHeight : 0);

  /** Where the view of this element ends at the top: below the header, unless it stands above it, as the menu does. */
  function edgeAbove(element) {
    const below = stuck() && spot.compareDocumentPosition(element) & Node.DOCUMENT_POSITION_FOLLOWING;
    return below ? spot.getBoundingClientRect().bottom : 0;
  }

  /** Ends the scrolling that still runs, so that quick steps are measured from where things come to rest. */
  function settle() {
    for (const { of, axis, to } of glides) of.scrollTo({ [axis]: to, behavior: "auto" });
    glides = [];
  }

  function go(item, smooth) {
    const scroll = reveal(item);
    item.focus({ preventScroll: true });
    scroll(smooth && !calm.matches);
  }

  /** Measures first and returns the scrolling to do, so that moving the focus never forces a second layout. */
  function reveal(item) {
    const zone = zoneOf(item);
    const box = item.getBoundingClientRect();
    const jobs = [];

    const track = item.closest("[data-track]");
    if (track) {
      const view = track.getBoundingClientRect();
      const room = Math.min(box.width * 0.55, (view.width - box.width) / 2); // shows the neighbour
      jobs.push({ of: track, axis: "left", at: track.scrollLeft, start: box.left - view.left, size: box.width,
        view: view.width, before: room, after: room });
    }

    if (getComputedStyle(zone).position !== "fixed") {
      const top = stuck() || innerHeight * SAFE;
      const view = innerHeight - top;
      const whole = zone.matches("[data-row]") ? zone.getBoundingClientRect() : box;
      // Tiles go right below the header, so that the eye finds them in the same spot every time.
      const large = whole.height > view * 0.4;
      const room = Math.max(0, Math.min(view * 0.15, (view - whole.height) / 2));
      jobs.push({ of: window, axis: "top", at: scrollY, start: whole.top - top, size: whole.height, view,
        before: large ? 0 : room, after: large ? view - whole.height : room,
        home: whole.bottom + scrollY <= innerHeight });
    }
    return (smooth) => jobs.forEach((job) => glide(job, smooth));
  }

  function glide({ of, axis, at, start, size, view, before, after, home }, smooth) {
    let to = at;
    if (home) to = 0;
    else if (start < before) to = at + start - before;
    else if (start + size > view - after) to = at + start + size + after - view;
    if (Math.abs(to - at) < 1) return;
    if (smooth) { // begins with half of the item in view, never with the focus out of sight
      const half = Math.min(size, view) / 2;
      const near = Math.min(Math.max(at, at + start + half - view), at + start + size - half);
      if (Math.abs(near - at) >= 1) of.scrollTo({ [axis]: near, behavior: "auto" });
      glides.push({ of, axis, to });
    }
    of.scrollTo({ [axis]: to, behavior: smooth ? "smooth" : "auto" });
  }

  /** Scrolls on through an item that is taller than the screen; false once its end is in view. */
  function readOn(item, sign) {
    const box = item.getBoundingClientRect();
    const top = stuck() || innerHeight * SAFE;
    const bottom = innerHeight * (1 - SAFE);
    const rest = sign > 0 ? box.bottom - bottom : top - box.top;
    if (box.height <= bottom - top || rest < 1) return false;
    const to = scrollY + sign * Math.min(rest, (bottom - top) * (holding ? 0.2 : 0.7));
    if (!calm.matches) glides.push({ of: window, axis: "top", to });
    scrollTo({ top: to, behavior: calm.matches ? "auto" : "smooth" });
    return true;
  }

  // The header with the focused tile's details

  const lines = {};
  for (const name of ["over", "title", "meta", "text"]) {
    const element = spot && spot.querySelector(`.spot-${name}`);
    if (element) lines[name] = { element, own: element.textContent };
  }
  let shown = null;
  let showing = 0;

  function describe(item, wait) {
    clearTimeout(showing);
    if (spot) showing = setTimeout(show, wait, item);
  }

  function show(item) {
    const title = item && item.querySelector(".tile-title");
    if (shown === (title ? item : null) || (!title && !spot.matches(".spot--page"))) return;
    shown = title ? item : null;
    const words = (kind) => [...item.querySelectorAll(kind)].map((element) => element.textContent.trim());
    const texts = title && {
      over: spot.dataset.over || "",
      title: title.textContent.trim(),
      meta: [...words(".tile-away"), ...words(".tile-note"), ...words(".tile-time"), words(".badge").join(" ")]
        .filter(Boolean).join(" · "),
      text: item.dataset.text || "",
    };
    const before = spot.textContent;
    for (const [name, { element, own }] of Object.entries(lines)) element.textContent = texts ? texts[name] : own;
    fit();
    if (!calm.matches && spot.textContent !== before) spot.firstElementChild.animate([{ opacity: 0.3 }, { opacity: 1 }], 160);
  }

  function fit() {
    if (!lines.title) return;
    const { element } = lines.title;
    spot.classList.remove("is-long");
    spot.classList.toggle("is-long", element.scrollWidth > element.clientWidth);
  }

  // Remembering

  function note(item) {
    const zone = zoneOf(item);
    last = item;
    lastZone = nameOf(zone);
    lastAt = allZones().indexOf(zone);
    places.set(lastZone, { key: keyOf(item), index: shapeOf(zone).items.indexOf(item) });
  }

  function save() {
    if (document.querySelector("[data-retry]")) return; // it stands in for the page whose place this is
    const lefts = [...tracks].map(([name, { by }]) => [name, by]);
    try {
      sessionStorage.setItem(store, JSON.stringify({ top: scrollY, zone: lastZone, places: [...places], lefts }));
    } catch (_) { /* storage is off or full: the page then opens at its start */ }
  }

  function scrollTrack(name, by) {
    const row = named(name);
    const track = row && row.querySelector("[data-track]");
    if (!track) return;
    track.scrollLeft = by;
    tracks.set(name, { track, by });
  }

  function saved() {
    const [visit] = performance.getEntriesByType("navigation");
    if (visit && visit.type === "navigate" && document.referrer !== location.href) return null;
    try {
      return JSON.parse(sessionStorage.getItem(store));
    } catch (_) {
      return null;
    }
  }

  // Keys, touch and mouse

  function using(kind) {
    if (root.dataset.input === kind) return;
    root.dataset.input = kind;
    try {
      sessionStorage.setItem("input", kind);
    } catch (_) { /* then each page finds out anew */ }
  }

  function likelyInput() {
    if (root.dataset.screen === "tv") return "keys";
    let known = null;
    try {
      known = sessionStorage.getItem("input");
    } catch (_) { /* unknown */ }
    if (known) return known;
    if (matchMedia("(hover: hover) and (pointer: fine)").matches) return "mouse";
    return navigator.maxTouchPoints > 0 ? "touch" : "keys";
  }

  /** Whether a text field needs this arrow for its own cursor. */
  function typing(field, { side, sign }) {
    if (field.matches("textarea")) return true;
    if (!field.matches("input") || !side || field.selectionStart === null) return false;
    return sign < 0 ? field.selectionEnd > 0 : field.selectionStart < field.value.length;
  }

  addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.isComposing || event.ctrlKey || event.altKey || event.metaKey
      || event.shiftKey) return;
    if (event.key === "Escape") {
      const up = [...document.querySelectorAll("[data-up]")].find(onPage);
      if (up) up.click();
      return;
    }
    const arrow = ARROWS[event.key];
    const active = document.activeElement;
    if (!arrow) glides = []; // it may scroll the page itself
    if (!arrow || typing(active, arrow)) return;
    event.preventDefault();
    if (event.repeat && performance.now() - lastStep < HOLD_STEP) return;
    lastStep = performance.now();
    holding = event.repeat;

    settle();
    using("keys");
    const from = [active, last].find(onPage);
    const box = from && from.getBoundingClientRect();
    if (!from || box.bottom <= edgeAbove(from) || box.top >= innerHeight || box.right <= 0 || box.left >= innerWidth) {
      const start = (from && inView(zoneOf(from))) || first(); // it was scrolled away by hand
      if (start) go(start, true);
      return;
    }
    if (!arrow.side && readOn(from, arrow.sign)) return;
    const to = next(from, arrow);
    // Held steps don't glide: the tile stays in its place while the row or page moves on under it.
    if (to || from !== active) go(to || from, !holding);
  });

  addEventListener("keydown", (event) => {
    if (event.key === "Tab") using("keys");
  }, true);
  addEventListener("pointerdown", (event) => {
    glides = [];
    using(event.pointerType === "touch" ? "touch" : "mouse");
  }, true);
  addEventListener("wheel", () => { glides = []; }, { passive: true });
  addEventListener("pointermove", (event) => {
    if (event.pointerType === "mouse" && (event.movementX || event.movementY)) using("mouse");
  }, { passive: true });
  addEventListener("pointerover", (event) => {
    if (root.dataset.input === "mouse") describe(event.target.closest(".tile"), 80);
  }, { passive: true });

  addEventListener("focusin", ({ target }) => {
    if (!target.matches(ITEMS)) return;
    note(target);
    describe(target, holding ? HOLD_STEP * 1.5 : 0); // while held, only once it rests
  });
  addEventListener("focusout", ({ relatedTarget }) => {
    if (!relatedTarget) requestAnimationFrame(rescue);
  });
  document.addEventListener("scroll", ({ target }) => {
    if (target === document || !target.matches("[data-row] [data-track]")) return;
    tracks.set(nameOf(target.closest("[data-row]")), { track: target, by: target.scrollLeft });
  }, { capture: true, passive: true });

  addEventListener("click", (event) => {
    const link = event.target.closest("a[href]");
    if (!link || event.defaultPrevented || event.button || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (link.matches("[data-up]") && history.length > 1 && document.referrer === link.href) {
      event.preventDefault();
      history.back();
    } else if (link.matches("[href^='#']")) { // a letter: leads to its first title, without a step in the history
      const item = document.getElementById(link.hash.slice(1));
      if (!item) return;
      event.preventDefault();
      settle();
      go(item, false);
      scrollBy({ top: item.getBoundingClientRect().top - (stuck() || innerHeight * SAFE), behavior: "auto" });
    }
  });

  addEventListener("resize", () => {
    glides = [];
    forget();
    fit();
    switchOff();
  });
  addEventListener("pagehide", save);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") save();
  });

  // The question before deleting

  let since = 0; // when it was first drawn since the last interruption; 0 before that
  let drawn = 0; // when it was last drawn, by the clock, which goes on while the device sleeps
  let watching = 0; // the request for its next picture
  let press = null; // the Delete on which a key or finger went down; false if it was off then, or went off since

  const DANGER = "[data-danger]";
  const isOn = (button) => button && button.getAttribute("aria-disabled") !== "true"
    && Math.abs(Date.now() - drawn) < LATE;

  function switchOff() {
    const button = document.querySelector(DANGER);
    since = 0;
    if (press) press = false;
    if (!button) return;
    button.type = "button";
    button.setAttribute("aria-disabled", "true");
    const start = document.querySelector("[data-start]");
    if (document.activeElement === button && onPage(start)) start.focus({ preventScroll: true });
    if (!watching) watching = requestAnimationFrame(watch);
  }

  /** Runs at every picture the page draws while the question is there, so it stands still while nobody can see it. */
  function watch() {
    const button = document.querySelector(DANGER);
    watching = button ? requestAnimationFrame(watch) : 0;
    if (!button) return;
    const now = Date.now();
    if (drawn && Math.abs(now - drawn) >= LATE) switchOff(); // before the first picture it is off anyway
    drawn = now;
    since = since || now;
    if (now - since < LATE || document.visibilityState === "hidden" || button.closest("[data-sending]")) return;
    button.type = "submit";
    button.removeAttribute("aria-disabled");
  }

  addEventListener("pagehide", switchOff);
  document.addEventListener("visibilitychange", switchOff);
  addEventListener("pageshow", ({ persisted }) => { // back on a page kept in memory: it asks anew
    if (!persisted) return;
    document.querySelectorAll("[data-sending]").forEach((form) => form.removeAttribute("data-sending"));
    switchOff();
  });

  const began = ({ target }) => {
    const button = target.closest(DANGER);
    press = button ? isOn(button) && button : null;
    if (press === false) since = 0; // too early: the second starts anew, or tapping on and on would delete
  };
  addEventListener("pointerdown", began, true);
  addEventListener("keydown", (event) => {
    if (!event.repeat) began(event);
    if (event.key === "Enter" && event.target.closest(DANGER)) event.preventDefault(); // it would press at once
  }, true);
  addEventListener("keyup", ({ key, target }) => {
    if (key === "Enter" && press && press === target.closest(DANGER)) press.click();
  }, true);
  addEventListener("click", (event) => {
    const button = event.target.closest(DANGER);
    if (button && (press === false || !isOn(button))) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
    press = null;
  }, true);
  addEventListener("submit", ({ target: form }) => {
    const button = form.querySelector(DANGER);
    if (!button) return;
    form.dataset.sending = "";
    button.setAttribute("aria-disabled", "true"); // unlike `disabled`, this keeps the focus
  });

  // Refreshing the library

  const SAYS = 6000; // ms for which it says what came of it
  // ms after which a press asks again: a TV that slept or a server without power may leave neither answer nor error
  const PATIENCE = 5000;
  let refreshing = null; // stops the request that is under way
  let asked = 0; // when it was sent, by the clock, which goes on while the device sleeps
  let saying = 0;

  function say(form, state, words) {
    clearTimeout(saying);
    form.dataset.refresh = state;
    form.querySelectorAll("[data-says]").forEach((element) => { element.textContent = words; });
    if (state === "said") saying = setTimeout(say, SAYS, form, "", "");
  }

  /** What came of it, in words: the server tells how many videos came and went, and which disks didn't answer. */
  function outcome({ added, gone, silent }) {
    const videos = (number) => (number === 1 ? "video" : "videos");
    const disks = silent.length > 1 ? `${silent.length} disks` : `the disk "${silent[0]}"`;
    const words = [added && `${added} new ${videos(added)}`, gone && `${gone} ${videos(gone)} gone`,
      silent.length && `${disks} didn't answer`].filter(Boolean).join(", ");
    return words && words[0].toUpperCase() + words.slice(1);
  }

  addEventListener("submit", async (event) => {
    const form = event.target;
    if (!form.matches("[data-refresh]")) return;
    event.preventDefault();
    if (refreshing) {
      if (Math.abs(Date.now() - asked) < PATIENCE) return;
      refreshing.abort();
    }
    asked = Date.now();
    refreshing = new AbortController();
    const { signal } = refreshing;
    say(form, "busy", "Refreshing…");
    let words = "The server didn't answer";
    let fresh = null;
    try {
      const answer = await fetch(form.action,
        { method: "POST", body: new URLSearchParams(new FormData(form)), headers: { accept: "application/json" }, signal });
      if (answer.ok) {
        words = outcome(await answer.json());
        const page = await fetch(location.href, { cache: "no-store", signal });
        if (page.ok) fresh = new DOMParser().parseFromString(await page.text(), "text/html");
      }
    } catch (_) { /* the server is gone, or the page is being left */ }
    if (signal.aborted) return;
    refreshing = null;
    const changed = fresh && renew(fresh);
    // The server may have found something by itself since this page was opened.
    say(form, "said", words || (changed ? "Up to date now" : "Nothing new"));
    if (changed === null && fresh) setTimeout(() => location.reload(), SAYS);
  });
  addEventListener("pagehide", () => {
    if (!refreshing) return;
    refreshing.abort();
    refreshing = null;
    say(document.querySelector("[data-refresh]"), "", "");
  });

  /** Brings the page up to date without moving what the person looks at. Tells whether anything changed, or null where
   *  the page is of another kind now, such as a library that was empty. */
  function renew(fresh) {
    const [main, now] = [document, fresh].map((page) => page.querySelector("main"));
    if (!now || main.className !== now.className) return null;
    settle();
    const active = document.activeElement;
    const inPlace = root.dataset.input === "keys" && onPage(active) ? active
      : (scrollY > 0 && allZones().filter((zone) => main.contains(zone)).map(inView).find(Boolean)) || null;
    const top = inPlace && inPlace.getBoundingClientRect().top;
    const leftOf = (tile) => tile.getBoundingClientRect().left;
    const rows = [...main.querySelectorAll("[data-track]")].map((track) => {
      const tile = track.contains(inPlace) ? inPlace
        : track.scrollLeft > 0 && [...track.children].find((one) => leftOf(one) >= 0);
      return tile && { track, tile, left: leftOf(tile) };
    }).filter(Boolean);

    root.style.overflowAnchor = "none"; // the browser would correct the place a second time
    const changed = merge(main, now);
    const heading = fresh.querySelector("[data-spot]");
    for (const [name, line] of Object.entries(lines)) {
      const element = heading && heading.querySelector(`.spot-${name}`);
      if (!element) continue;
      line.own = element.textContent;
      if (!shown) line.element.textContent = line.own;
    }
    if (shown && changed) {
      const item = shown;
      shown = undefined; // or `show` would take its words for the same
      show(item.isConnected ? item : null);
    }

    if (active.isConnected && document.activeElement !== active) active.focus({ preventScroll: true });
    for (const { track, tile, left } of rows) if (tile.isConnected) track.scrollLeft += leftOf(tile) - left;
    if (inPlace && inPlace.isConnected) scrollBy({ top: inPlace.getBoundingClientRect().top - top, behavior: "auto" });
    requestAnimationFrame(() => requestAnimationFrame(() => { root.style.overflowAnchor = ""; }));
    return changed;
  }

  // Keeping up with the library while the page stays open or was away: new videos, artwork that came later

  const OFTEN = 60000; // ms between two looks at the server
  const AWAY = 30000; // ms hidden after which it looks at once
  let tag = null; // what the server called the page it sent last
  let hiddenAt = Date.now();

  async function update() {
    if (refreshing || document.visibilityState === "hidden" || document.querySelector(`${DANGER},[data-retry]`)) return;
    try {
      const page = await fetch(location.href, { cache: "no-cache" });
      if (page.redirected) location.replace(page.url); // a video turned out to be a film
      else if (page.status === 404) location.reload();
      if (!page.ok || page.redirected || refreshing || page.headers.get("etag") === tag) return;
      const fresh = new DOMParser().parseFromString(await page.text(), "text/html");
      tag = page.headers.get("etag");
      if (renew(fresh) === null) location.reload();
    } catch (_) { /* no answer; the page stays as it is */ }
  }

  setInterval(update, OFTEN);
  addEventListener("pageshow", ({ persisted }) => persisted && update());
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") hiddenAt = Date.now();
    else if (Math.abs(Date.now() - hiddenAt) > AWAY) update();
  });

  const PART = 120;
  const GRID = "[data-grid]";
  const nameIn = (element) => keyOf(element) || element.className || element.tagName;
  const inside = (parent) => (parent.matches(GRID) ? [...parent.querySelectorAll(".part > *")] : [...parent.children]);

  /** Makes the children of `old` those of `now`, keeping every element that is in both, and tells whether any changed. */
  function merge(old, now) {
    let changed = false;
    const known = new Map();
    for (const element of inside(old)) {
      if (known.has(nameIn(element))) element.remove();
      else known.set(nameIn(element), element);
    }
    const wanted = inside(now).map((element) => {
      const kept = known.get(nameIn(element));
      known.delete(nameIn(element));
      if (kept && (element.matches("[data-track]") || element.querySelector("[data-track],.part"))) {
        changed = merge(kept, element) || changed;
        return kept;
      }
      const broken = kept ? [...kept.querySelectorAll("img[style]")] : []; // hidden by `clear`, below
      broken.forEach((picture) => picture.removeAttribute("style"));
      if (kept && kept.isEqualNode(element)) {
        broken.forEach(clear);
        return kept;
      }
      changed = true;
      const copy = document.importNode(element, true);
      if (!kept) return copy;
      for (const { name } of [...kept.attributes]) if (!copy.hasAttribute(name)) kept.removeAttribute(name);
      for (const { name, value } of copy.attributes) kept.setAttribute(name, value);
      kept.replaceChildren(...copy.childNodes);
      return kept;
    });
    known.forEach((element) => element.remove());
    if (!now.matches(GRID)) line(old, wanted);
    else {
      for (let i = 0; i * PART < wanted.length; i++) {
        if (!old.children[i]) old.append(Object.assign(document.createElement("div"), { className: "part" }));
        line(old.children[i], wanted.slice(i * PART, (i + 1) * PART));
      }
      [...old.children].forEach((part) => part.firstElementChild || part.remove());
    }
    return changed || known.size > 0;
  }

  /** Puts the elements in this order, and touches only those that aren't in their place. */
  function line(parent, elements) {
    let next = parent.firstElementChild;
    for (const element of elements) {
      if (element === next) next = next.nextElementSibling;
      else parent.insertBefore(element, next);
    }
  }

  // Content that changes later

  /** Finds a new place for a focus that went away with its item. */
  function rescue() {
    if (root.dataset.input !== "keys" || onPage(last)) return;
    const active = document.activeElement;
    if (active && active !== document.body && active !== last) return;
    const item = [document.querySelector("[data-start=always]")].find(onPage) || (last && nearby()) || first();
    if (item) go(item, false);
  }

  new MutationObserver((records) => {
    const own = [spot, document.querySelector("[data-refresh]")].filter(Boolean);
    if (records.every(({ target }) => own.some((element) => element.contains(target)))) return;
    glides = [];
    forget();
    switchOff();
    for (const [name, { track, by }] of tracks) if (!track.isConnected) scrollTrack(name, by);
    rescue();
  }).observe(document.body, {
    childList: true, characterData: true, subtree: true,
    attributes: true, attributeFilter: ["hidden", "disabled", "href", "value"],
  });

  // Artwork that can't be loaded leaves the tile's name instead of a broken picture

  const clear = (picture) => { picture.style.visibility = "hidden"; };
  addEventListener("error", ({ target }) => target instanceof HTMLImageElement && clear(target), true);
  [...document.images].filter((picture) => picture.complete && !picture.naturalWidth).forEach(clear);

  // Opening the page

  history.scrollRestoration = "manual";
  root.dataset.input = likelyInput();
  const before = saved();
  if (before) {
    before.places.forEach(([name, place]) => places.set(name, place));
    before.lefts.forEach(([name, by]) => scrollTrack(name, by));
    scrollTo(0, before.top);
  }
  fit();
  const zone = before && named(before.zone);
  const start = document.querySelector("[data-start=always]") || (zone && recall(zone)) || first();
  if (root.dataset.input === "keys") {
    if (start) go(start, false);
  } else if (!before && start && start.matches("[data-start]") && start.closest("[data-track]")) {
    reveal(start)(false); // the last opened episode; Play stays below its title
  }
  switchOff();
  if (performance.getEntriesByType("navigation")[0]?.type === "back_forward") update(); // it may be an old copy
})();
