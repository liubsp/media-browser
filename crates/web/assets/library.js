// Has the disks looked at again, and keeps an open page up to date with the library.
//
//   data-refresh  on the form with the button that has the disks looked at again. The script then sends it without
//                 leaving the page, shows how it goes in the elements with data-says and in data-refresh itself (empty,
//                 "busy" or "said"), and brings what is new into the page. See "Refresh" in style.css.
//
// It comes after focus.js, whose `holdStill` keeps in place what the person looks at.

(() => {
  "use strict";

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
    return window.holdStill(() => merge(main, now), fresh.querySelector("[data-spot]"));
  }

  // Keeping up with the library while the page stays open or was away: new videos, artwork that came later

  const OFTEN = 60000; // ms between two looks at the server
  const AWAY = 30000; // ms hidden after which it looks at once
  let tag = null; // what the server called the page it sent last
  let hiddenAt = Date.now();

  async function update() {
    const isLeftAlone = location.pathname.startsWith("/delete") || document.querySelector("[data-retry]");
    if (refreshing || document.visibilityState === "hidden" || isLeftAlone) return;
    try {
      const page = await fetch(location.href, { cache: "no-cache" });
      if (page.redirected) location.replace(page.url); // a video turned out to be a film
      else if (page.status === 404 && !("gone" in document.documentElement.dataset)) location.reload();
      if (!page.ok || page.redirected || refreshing) return;
      // The server may have been away when a picture was asked for.
      [...document.images].filter((picture) => picture.style.visibility).forEach((picture) => { picture.src = picture.src; });
      if (page.headers.get("etag") === tag) return;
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
  const nameIn = (element) => element.getAttribute("href") || element.id || element.name || element.className || element.tagName;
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

  // Artwork that can't be loaded leaves the tile's name instead of a broken picture

  const clear = (picture) => { picture.style.visibility = "hidden"; };
  addEventListener("error", ({ target }) => target instanceof HTMLImageElement && clear(target), true);
  addEventListener("load", ({ target }) => target instanceof HTMLImageElement && target.removeAttribute("style"), true);
  [...document.images].filter((picture) => picture.complete && !picture.naturalWidth).forEach(clear);

  if (performance.getEntriesByType("navigation")[0]?.type === "back_forward") update(); // it may be an old copy
})();
