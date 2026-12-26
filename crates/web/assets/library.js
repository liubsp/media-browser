// Has the disks looked at again, keeps an open page up to date with the library, and searches with every letter typed.
//
//   data-refresh  on the form with the button that has the disks looked at again. The script sends it without leaving the
//                 page, and shows how it goes in data-refresh itself (empty, "busy" or "said") and in the elements with
//                 data-says, which holds what they say before. See "More" in style.css.
//
// It comes after focus.js, whose `holdStill` keeps in place what the person looks at, and after open.js, whose `goOn` alone
// leads away from a page.

(() => {
  "use strict";

  // Refreshing the library

  // ms after which a press asks again: a TV that slept or a server without power may leave neither answer nor error
  const PATIENCE = 5000;
  let refreshing = null; // stops the request that is under way
  let asked = 0; // when it was sent, by the clock, which goes on while the device sleeps

  /** Without words it says again what it said at first. */
  function say(form, state, words) {
    form.dataset.refresh = state;
    form.querySelectorAll("[data-says]").forEach((element) => { element.textContent = words || element.dataset.says; });
  }

  /** What came of it, in words: the server tells how many videos came and went, and which disks didn't answer. */
  function outcome({ added, gone, silent }) {
    const videos = (number) => (number === 1 ? "video" : "videos");
    const disks = silent.length > 1 ? `${silent.length} disks` : `the disk "${silent[0]}"`;
    const words = [added && `${added} new ${videos(added)}`, gone && `${gone} ${videos(gone)} gone`,
      silent.length && `${disks} didn't answer`].filter(Boolean).join(", ");
    return words ? words[0].toUpperCase() + words.slice(1) : "Nothing new";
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
    try {
      const answer = await fetch(form.action, { method: "POST", headers: { accept: "application/json" }, signal });
      if (answer.ok) words = outcome(await answer.json());
      else if (answer.status === 500) { // it did, but the pages don't understand it, and this answer is a page that says why
        words = new DOMParser().parseFromString(await answer.text(), "text/html").querySelector("h1")?.textContent ?? words;
      }
    } catch (_) { /* the server is gone, or the page is being left */ }
    if (signal.aborted) return;
    refreshing = null;
    say(form, "said", words);
  });
  addEventListener("pagehide", () => {
    if (!refreshing) return;
    refreshing.abort();
    refreshing = null;
    say(document.querySelector("[data-refresh]"), "");
  });

  // The page of a video as the server sent it last, without what was said on it since, such as that no player came up.
  let sent = document.querySelector("main.video")?.cloneNode(true);
  sent?.querySelectorAll("img").forEach((picture) => picture.removeAttribute("style"));

  /** Brings the page up to date without moving what the person looks at. Tells whether anything changed, or null where
   *  the page is of another kind now, such as a library that was empty. */
  function renew(fresh) {
    const [main, now] = [document, fresh].map((page) => page.querySelector("main"));
    if (!now || main.className !== now.className) return null;
    if (sent?.isEqualNode(now)) return false;
    const changed = window.holdStill(() => merge(main, now), fresh.querySelector("[data-spot]"));
    if (sent) sent = now;
    return changed;
  }

  // Keeping up with the library while the page stays open or was away: new videos, artwork that came later

  const OFTEN = 60000; // ms between two looks at the server
  const SOON = 5000; // ms after opening a page, for which the server looks at the disks: by then it knows what is new
  const AWAY = 30000; // ms hidden after which it looks at once
  let tag = null; // what the server called the page it sent last
  let hiddenAt = Date.now();

  async function update() {
    const isLeftAlone = location.pathname.startsWith("/delete") || document.querySelector("[data-retry],[data-refresh]");
    if (document.visibilityState === "hidden" || isLeftAlone) return;
    const { href } = location;
    const isOld = () => location.href !== href; // more was typed meanwhile, and its answer may be there already
    try {
      const page = await fetch(href, { cache: "no-cache" });
      if (isOld()) return;
      const isNews = page.status === 404 && !("gone" in document.documentElement.dataset);
      if (page.redirected || isNews) window.goOn(page); // a video turned out to be a film, or it is gone
      if (!page.ok || page.redirected) return;
      // The server may have been away when a picture was asked for.
      [...document.images].filter((picture) => picture.style.visibility).forEach((picture) => { picture.src = picture.src; });
      if (page.headers.get("etag") === tag) return;
      const fresh = new DOMParser().parseFromString(await page.text(), "text/html");
      if (isOld()) return;
      tag = page.headers.get("etag");
      if (renew(fresh) === null) window.goOn(page);
    } catch (_) { /* no answer; the page stays as it is */ }
  }

  setInterval(update, OFTEN);
  setTimeout(update, SOON);
  addEventListener("pageshow", ({ persisted }) => persisted && update());
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") hiddenAt = Date.now();
    else if (Math.abs(Date.now() - hiddenAt) > AWAY) update();
  });

  // What is searched for goes into the address, so that whoever comes back finds the same, and into the field as the server
  // sends it, or it would count as changed and lose the focus.
  addEventListener("input", ({ target }) => {
    if (!target.closest("[role=search]")) return;
    const words = target.value.trim();
    if (words === target.getAttribute("value")) return;
    target.setAttribute("value", words);
    history.replaceState(history.state, "", words ? `?${new URLSearchParams({ q: words })}` : location.pathname);
    update();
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
