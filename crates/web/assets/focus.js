// Movement with arrow keys, for a remote or a keyboard, on pages whose links and buttons also work without it.
// It works on any markup that carries these attributes:
//
//   data-row    on an element whose links and buttons stand in one line: a row of tiles, the menu, a button bar.
//               Up and down leave it; coming back finds the place it had.
//   data-track  on the element inside a row that scrolls sideways.
//   data-grid   on an element whose links wrap into lines, or stand below each other (a list). Coming back from beside
//               it finds the place it had.
//   data-start  on the link or button that has the focus when the page opens: Play, the first episode, the first
//               search result. Without it, that is the first one in <main>. Coming back to a page finds the place it had
//               instead, except with data-start="always": Keep, on the question before deleting.
//               data-start="last": the episode opened last, to which a page opened by touch scrolls too.
//   data-up     on the link one level up; the first one in sight counts. Escape follows it too. When the page before is
//               the one it names, not counting questions before deleting, it goes back in the history, so that the
//               place there is kept.
//   data-next   on the link to the next episode. It takes this page's place in the history, so that after an evening of
//               episodes one step back leads to where the first was opened, and there to the last one.
//   data-spot   on the header that shows the details of the focused tile, see style.css. It holds elements with the
//               classes spot-title, spot-meta and spot-text; the server fills them for a page where no tile has the
//               focus. With data-spot="still" they stay like that whatever has the focus. A title that doesn't fit gets
//               smaller type (the class is-long).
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
//
// question.js holds what guards the question before deleting, library.js what keeps an open page up to date.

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
  const HOLD_STEP = 120; // ms between two steps while an arrow is held
  const SAFE = 0.05; // the part of the height that a TV may cut off at the top and the bottom

  const root = document.documentElement;
  const spot = document.querySelector("[data-spot]");
  const store = () => `place ${location.pathname}${location.search}`; // a search changes it, see library.js
  const calm = matchMedia("(prefers-reduced-motion: reduce)");

  let zones = null; // rows, grids and lone links in page order; null after the page changed
  let shapes = new WeakMap(); // for each zone, its items and the length of its lines
  let last = null; // the item that had the focus last
  let lastZone = null; // the name of its zone
  let lastAt = 0; // the number of its zone
  let lastStep = 0; // when the focus last moved
  let holding = false; // whether an arrow is being held
  // Where the scrolling that may still run will end, and where some that was ended has to stay. Both are emptied when the
  // page changes, as places move.
  let glides = [];
  let rests = [];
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
    const at = all.indexOf(zone);
    const here = (side ? from : zone).getBoundingClientRect();
    // To the side a zone begins and ends where its items do: its box may run on beneath what is fixed there.
    const begin = (zone) => shapeOf(zone).items[0].getBoundingClientRect().left;
    const end = (zone) => shapeOf(zone).items.slice(0, shapeOf(zone).line).pop().getBoundingClientRect().right;
    let nearest = null;
    let least = Infinity;
    // Up and down follow the order of the page. What stands beside something may come before or after it there.
    for (const other of side ? all : sign > 0 ? all.slice(at + 1) : all.slice(0, at).reverse()) {
      const there = other.getBoundingClientRect();
      if (other === zone || !there.width || !shapeOf(other).items.length) continue;
      const gap = side
        ? (sign > 0 ? begin(other) - here.right : here.left - end(other))
        : (sign > 0 ? there.top - here.bottom : here.top - there.bottom);
      if (gap <= -4) continue;
      if (!side) return enter(other, from, { side, sign });
      if (gap < least && there.top < here.bottom && there.bottom > here.top) [nearest, least] = [other, gap];
    }
    return nearest && enter(nearest, from, { side, sign });
  }

  function enter(zone, from, { side, sign }) {
    const { items, line } = shapeOf(zone);
    let near = items;
    if (!zone.matches("[data-grid]")) {
      const known = recall(zone) || items.find((item) => item.matches("[data-start],[aria-current],[aria-pressed=true]"));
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
    if (!glides.length) return;
    // Chrome may still add what the scrolling did meanwhile, and rest a little further on: a few pictures later it no
    // longer does. Until then the place holds, unless something else moves it.
    const until = performance.now() + 300;
    const isHeld = rests.length > 0;
    rests.push(...glides.map((glide) => ({ ...glide, until })));
    glides = [];
    const hold = () => rests.forEach(({ of, axis, to }) => of.scrollTo({ [axis]: to, behavior: "auto" }));
    hold();
    if (!isHeld) requestAnimationFrame(function next(now) {
      hold();
      rests = rests.filter((rest) => now < rest.until);
      if (rests.length) requestAnimationFrame(next);
    });
  }

  function letGo() {
    glides = [];
    rests = [];
  }

  /** Something else is about to scroll this way. */
  function letGoOf(of, axis) {
    const isOther = (one) => one.of !== of || one.axis !== axis;
    glides = glides.filter(isOther);
    rests = rests.filter(isOther);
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
    letGoOf(of, axis);
    smooth = smooth && Math.abs(to - at) > 40; // Chrome may drop a short one, and nobody sees it glide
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
    letGoOf(window, "top");
    if (!calm.matches) glides.push({ of: window, axis: "top", to });
    scrollTo({ top: to, behavior: calm.matches ? "auto" : "smooth" });
    return true;
  }

  // The header with the focused tile's details

  const lines = {};
  for (const name of ["title", "meta", "text"]) {
    const element = spot && spot.querySelector(`.spot-${name}`);
    if (element) lines[name] = { element, own: element.textContent };
  }
  const isStill = spot && spot.dataset.spot === "still";
  let shown = null;
  let isFirst = true; // what a page opens with has nothing to change from
  let showing = 0;

  function describe(item, wait) {
    clearTimeout(showing);
    if (spot && !isStill) showing = setTimeout(show, wait, item);
  }

  function show(item) {
    const title = item && item.querySelector(".tile-title");
    if (shown === (title ? item : null) || (!title && !spot.matches(".spot--page"))) return;
    shown = title ? item : null;
    const words = (kind) => [...item.querySelectorAll(kind)].map((element) => element.textContent.trim());
    const texts = title && {
      title: title.textContent.trim(),
      meta: [...words(".tile-away"), ...words(".tile-note"), ...words(".tile-time"), words(".badge").join(" ")]
        .filter(Boolean).join(" · "),
      text: item.dataset.text || "",
    };
    const before = spot.textContent;
    for (const [name, { element, own }] of Object.entries(lines)) element.textContent = texts ? texts[name] : own;
    fit();
    if (!isFirst && !calm.matches && spot.textContent !== before) {
      spot.firstElementChild.animate([{ opacity: 0.3 }, { opacity: 1 }], 160);
    }
    isFirst = false;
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
    // The one stands in for the page whose place this is, the other is only passed on the way to it.
    if (document.querySelector("[data-retry]") || "passing" in root.dataset) return;
    const lefts = [...tracks].map(([name, { by }]) => [name, by]);
    try {
      sessionStorage.setItem(store(), JSON.stringify({ top: scrollY, zone: lastZone, places: [...places], lefts }));
    } catch (_) { /* storage is off or full: the page then opens at its start */ }
  }

  /** From which episode one went on to which, as `data-next` leads. */
  function wentOn() {
    try {
      return JSON.parse(sessionStorage.getItem("went on")) || {};
    } catch (_) {
      return {};
    }
  }

  function setWentOn(from, to) {
    const { [from]: _, [to]: __, ...further } = wentOn(); // no way leads back to where it began
    if (to) further[from] = to;
    try {
      sessionStorage.setItem("went on", JSON.stringify(further));
    } catch (_) { /* then Back leads to the episode one began with */ }
  }

  /** Whoever left a page for an episode and went on from there comes back to the last one, where the page has it: perhaps in
   *  another row, that of the next season. Returns the name of the zone to begin in, for that of the one that was left. */
  function comeBack(begin) {
    const further = wentOn();
    let isDone = false;
    for (const [name, place] of [...places]) {
      let { key } = place;
      while (further[key]) key = further[key];
      const has = (zone) => shapeOf(zone).items.some((item) => keyOf(item) === key);
      const zone = key !== place.key && ([named(name)].filter(Boolean).find(has) || allZones().find(has));
      if (!zone) continue;
      places.set(nameOf(zone), { ...place, key });
      if (name === begin) begin = nameOf(zone);
      isDone = true;
    }
    if (isDone) sessionStorage.removeItem("went on"); // from now on, whoever chooses an earlier one means it
    return begin;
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
      return JSON.parse(sessionStorage.getItem(store()));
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
    if (!arrow) letGo(); // it may scroll the page itself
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
    letGo();
    using(event.pointerType === "touch" ? "touch" : "mouse");
  }, true);
  addEventListener("wheel", letGo, { passive: true });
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

  /** How many steps back this page is; 0 where others than questions before deleting lie between. */
  function stepsBackTo(address) {
    if (!window.navigation) return document.referrer === address && history.length > 1 ? 1 : 0;
    const pages = navigation.entries().slice(0, navigation.currentEntry.index).reverse();
    const at = pages.findIndex(({ url }) => !url || !new URL(url).pathname.startsWith("/delete"));
    return at >= 0 && pages[at].url === address ? at + 1 : 0;
  }

  addEventListener("click", (event) => {
    const link = event.target.closest("a[href]");
    if (!link || event.defaultPrevented || event.button || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const steps = link.matches("[data-up]") && stepsBackTo(link.href);
    if (steps) {
      event.preventDefault();
      history.go(-steps);
    } else if (link.matches("[data-next]")) {
      event.preventDefault();
      setWentOn(location.pathname, link.getAttribute("href"));
      location.replace(link.href);
    }
  });

  addEventListener("resize", () => {
    letGo();
    forget();
    fit();
  });
  addEventListener("pagehide", save);
  addEventListener("pageshow", ({ persisted }) => { // the browser kept the page as it was
    const zone = persisted && named(comeBack(lastZone));
    const item = zone && root.dataset.input === "keys" && recall(zone);
    if (item && item !== last) go(item, false);
  });
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") save();
  });

  // Content that changes later

  /** Runs `change`, which brings the page up to date and tells whether anything changed, without moving what the person
   *  looks at. `heading` is the new header, or null. For library.js. */
  window.holdStill = (change, heading) => {
    settle();
    const main = document.querySelector("main");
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
    const changed = change();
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
  };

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
    letGo();
    forget();
    for (const [name, { track, by }] of tracks) if (!track.isConnected) scrollTrack(name, by);
    rescue();
  }).observe(document.body, {
    childList: true, characterData: true, subtree: true,
    attributes: true, attributeFilter: ["hidden", "disabled", "href", "value"],
  });

  /** A page one comes back to is drawn from its top before it is at its place again, and the browser would ask for the
   *  pictures there first. So they wait until now: first come those in sight, the nearest to `start` before the others, and
   *  then the browser goes on by itself. */
  function letPicturesCome(start) {
    if (!("returning" in root.dataset)) return;
    const sight = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
    const isSeen = (box) => box.bottom > 0 && box.right > 0 && box.top < sight.bottom && box.left < sight.right;
    const boxOf = (element) => element.getBoundingClientRect();
    const middle = ({ left, top, right, bottom }) => [(left + right) / 2, (top + bottom) / 2];
    const [x, y] = middle(start ? boxOf(start.querySelector(".tile-art") || start) : sight);
    const far = (box) => Math.hypot(middle(box)[0] - x, middle(box)[1] - y);
    // Only what is in a part in sight is measured: the browser hasn't laid out the others.
    [...document.querySelectorAll("[data-track], .part, .video-art")].filter((part) => isSeen(boxOf(part)))
      .flatMap((part) => [...part.querySelectorAll("img")])
      .map((picture) => ({ picture, box: boxOf(picture.parentElement) }))
      .filter(({ box }) => isSeen(box))
      .sort((a, b) => far(a.box) - far(b.box))
      .forEach(({ picture }) => {
        picture.loading = "eager"; // asks for it at once
        picture.loading = "lazy"; // as the server sent it, or `merge` in library.js would take it for another
      });
    delete root.dataset.returning;
  }

  // Opening the page

  history.scrollRestoration = "manual";
  setWentOn(location.pathname); // whoever comes back from here comes back to this one
  root.dataset.input = likelyInput();
  const before = saved();
  if (before) {
    before.places.forEach(([name, place]) => places.set(name, place));
    before.zone = comeBack(before.zone);
    before.lefts.forEach(([name, by]) => scrollTrack(name, by));
    scrollTo(0, before.top);
  }
  fit();
  const zone = before && named(before.zone);
  const start = document.querySelector("[data-start=always]") || (zone && recall(zone)) || first();
  if (root.dataset.input === "keys") {
    if (start) go(start, false);
  } else if (!before && start && start.matches("[data-start=last]")) {
    reveal(start)(false);
  }
  letPicturesCome(start);
})();
