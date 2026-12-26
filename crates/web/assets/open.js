// What a page needs before it is drawn, and opening a video in the player. Moving around is in focus.js.
//
// It stands in the head without `defer`. The page works without it too: Play is a plain link then.
//
//   data-play       on the link that plays. It is asked for the player's link, which then opens from here, so that the
//                   page stays as it is and the server's answer has put the video among those recently played before.
//   data-no-answer  on a hidden .notice: what to say when the server didn't answer; data-no-player: when no player came up,
//                   left out where the player's link is a file to download.
//   data-gone       on <html>: the page of something that isn't there any more. Going back never stops there.
//   data-retry      on <main>: the server can't be reached. The page asks again until it can.

(() => {
  "use strict";

  const PLAYER_WAIT = 4000; // ms in which a player comes up, on a slow TV too
  const RETRY = 3000; // ms between two tries to reach the server
  const root = document.documentElement;

  // A tablet may call itself a computer. The server reads this to choose the player, so the first page is loaded again.
  const isCoarse = matchMedia("(pointer: coarse)").matches;
  const isTablet = navigator.maxTouchPoints > 1 && (isCoarse || /Macintosh/.test(navigator.userAgent));
  const isKnown = () => /(^|; )touch=1/.test(document.cookie);
  const wasKnown = isKnown();
  document.cookie = `touch=1; path=/; samesite=lax; max-age=${isTablet ? 34560000 : 0}`;
  if (!wasKnown && isKnown() && !/Android|iPhone|iPad/.test(navigator.userAgent)) location.reload();
  // The app says that it is the app, not on what it runs.
  if (navigator.maxTouchPoints > 0 && isCoarse) root.removeAttribute("data-screen");

  // Going back after a deletion must not stop at pages of what is gone, which the browser may have kept. They stay unseen
  // until the server was asked, but no longer than this. (With `visibility` they couldn't take the focus either.)
  const UNSEEN = 1000; // ms
  const DELETED = "deleted"; // the queries of the questions that were answered with Delete in this tab
  const [visit] = performance.getEntriesByType("navigation");
  const isBack = visit && visit.type === "back_forward";
  const show = () => { root.style.opacity = ""; };

  const LEAVING = 30000; // ms that the next page may take to come
  let leftAt = 0; // when the browser set out for another page, by a press or by itself
  let isGoingBack = false;
  let isAfterDeletion = false; // whether one came back to this page, and it may be about something deleted
  const isLeaving = () => isGoingBack || Math.abs(Date.now() - leftAt) < LEAVING;
  addEventListener("beforeunload", () => { leftAt = Date.now(); });

  function goBack(steps) {
    root.style.opacity = "0";
    isGoingBack = true;
    history.go(-steps);
    setTimeout(() => {
      const isGone = isAfterDeletion;
      isGoingBack = isAfterDeletion = false;
      delete root.dataset.passing;
      const isFirst = !isLeaving() && !window.navigation?.canGoBack; // else the page before it takes long
      if (isGone && isFirst) location.reload(); // it then says that it is gone
      else show();
    }, UNSEEN);
  }

  /** Leads on from a page that isn't what the server has any more, as this answer to its address tells. Here and in
   *  library.js several looks at the server may find that out at once, and the person may be on the way elsewhere: so only
   *  this leads away, and only where nothing does already. */
  window.goOn = ({ status, redirected, url }) => {
    if (isLeaving()) return;
    if (status === 404 && isAfterDeletion) goBack(1);
    else if (redirected) location.replace(url);
    else location.reload(); // it then says what is the matter
  };

  function deleted() {
    try {
      return JSON.parse(sessionStorage.getItem(DELETED)) || [];
    } catch (_) {
      return []; // then pages kept by the browser show until they are brought up to date
    }
  }

  /** Whether the page at this address may be about what this question was about. Which series an episode belongs to can't be
   *  told here. */
  function isAbout({ pathname, searchParams }, question) {
    const asked = new URLSearchParams(question);
    const [kind, id] = asked.has("item") ? ["item", asked.get("item")] : ["series", asked.get("series")];
    return pathname.split("/").includes(id) || searchParams.get(kind) === id
      || (kind === "series" && pathname.startsWith("/episode/"));
  }

  /** A deletion leads on to a page that often is the very one it began from. That one has the place one had there, and what
   *  one came from is one step back, not behind the pages about the deletion: so this goes back to it. */
  function returnToPlace() {
    const question = deleted().pop();
    if (location.pathname === "/delete") return; // nothing was deleted, and it asks again
    if (!question || !window.navigation || document.referrer !== `${location.origin}/delete${question}`) return;
    const pages = navigation.entries().slice(0, navigation.currentEntry.index).reverse();
    const at = pages.findIndex(({ url }) => url === location.href || !url || !isAbout(new URL(url), question));
    if (at < 0 || pages[at].url !== location.href) return;
    root.dataset.passing = ""; // see `save` in focus.js
    goBack(at + 1);
  }

  async function check() {
    isAfterDeletion = deleted().some((question) => isAbout(new URL(location.href), question));
    if (!isAfterDeletion) return;
    root.style.opacity = "0";
    setTimeout(show, UNSEEN);
    const answer = await fetch(location.href, { cache: "no-store" }).catch(() => null);
    if (answer?.status === 404) return window.goOn(answer);
    if (answer?.ok) isAfterDeletion = false; // it was about something else
    show();
  }

  // One finds a page one comes back to as it was left, with its pictures. Where the browser builds it anew, it still has
  // them, but would unpack them one after the other before one's eyes. So the last page stays on the screen, as a view
  // transition, until those in sight are there, or its time in style.css is up.
  const isBuilt = new Promise((done) => { addEventListener("DOMContentLoaded", done); }); // and focus.js has found the place
  const frame = () => new Promise(requestAnimationFrame);

  async function picturesInSight() {
    await isBuilt;
    const isInSight = ({ top, bottom }) => bottom > 0 && top < innerHeight;
    const pictures = [...document.images].filter((picture) => isInSight(picture.getBoundingClientRect()));
    pictures.forEach((picture) => Object.assign(picture, { loading: "eager", decoding: "sync" }));
    await Promise.allSettled(pictures.map((picture) => picture.decode()));
    await frame();
    await frame(); // they are drawn
  }

  if (isBack) picturesInSight(); // without view transitions, before Chrome 126, that at least takes less time
  for (const event of ["pageswap", "pagereveal"]) {
    addEventListener(event, async ({ viewTransition, activation }) => {
      if (!viewTransition) return;
      viewTransition.ready.catch(() => {}); // else one that was skipped counts as an error
      if (event === "pageswap" && activation?.navigationType === "traverse") return;
      if (event === "pagereveal") await picturesInSight();
      viewTransition.skipTransition();
    });
  }
  if (isBack && "gone" in root.dataset) goBack(1);
  else if (isBack) check();
  else if (visit?.type === "navigate") returnToPlace();
  addEventListener("pageshow", ({ persisted }) => { // the browser kept the page as it was left
    if (!persisted) return;
    leftAt = 0;
    isGoingBack = false;
    delete root.dataset.passing;
    show();
    check();
  });
  addEventListener("submit", ({ target }) => {
    if (!target.querySelector("[data-danger]")) return;
    try {
      sessionStorage.setItem(DELETED, JSON.stringify([...deleted(), location.search]));
    } catch (_) { /* see `deleted` */ }
  });

  function say(which) {
    const notice = document.querySelector("[data-no-answer]");
    if (!notice) return;
    const words = which && notice.dataset[which];
    notice.textContent = words || "";
    notice.hidden = !words;
  }

  let opening = new AbortController(); // ends the wait for the player of the last press

  addEventListener("click", async (event) => {
    const play = event.target.closest("[data-play]");
    if (!play || event.button || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    say(null);
    leftAt = 0; // whoever presses here is still here; the player of an earlier press may count as a page that comes
    opening.abort();
    const { signal } = opening = new AbortController();
    let link = null;
    try {
      const answer = await fetch(play.href, { headers: { accept: "application/json" }, cache: "no-store" });
      if ([404, 500].includes(answer.status)) return window.goOn(answer); // it is gone, or the server is of another version
      if (answer.ok) ({ link } = await answer.json());
    } catch (_) { /* no answer */ }
    if (signal.aborted || isLeaving()) return;
    if (!link) return say("noAnswer");
    const late = setTimeout(say, PLAYER_WAIT, "noPlayer");
    signal.addEventListener("abort", () => clearTimeout(late));
    // A slow player may come up after that was said.
    const came = () => { opening.abort(); say(null); };
    addEventListener("blur", came, { signal });
    addEventListener("pagehide", came, { signal });
    document.addEventListener("visibilitychange", came, { signal });
    location.href = link;
  });

  async function retry() {
    const answer = await fetch(location.href, { cache: "no-store" }).catch(() => null);
    if (answer && ![502, 503, 504].includes(answer.status)) window.goOn(answer);
    setTimeout(retry, RETRY);
  }
  addEventListener("DOMContentLoaded", () => {
    if (document.querySelector("[data-retry]")) setTimeout(retry, RETRY);
  });
})();
