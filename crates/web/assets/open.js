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
  const show = () => { root.style.opacity = ""; delete root.dataset.passing; };

  function goOnBack() {
    root.style.opacity = "0";
    history.back();
    setTimeout(show, UNSEEN); // there was nothing before it
  }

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
    root.style.opacity = "0";
    root.dataset.passing = ""; // see `save` in focus.js
    history.go(-at - 1);
    setTimeout(show, UNSEEN);
  }

  async function check() {
    if (!deleted().some((question) => isAbout(new URL(location.href), question))) return;
    root.style.opacity = "0";
    setTimeout(show, UNSEEN);
    const status = await fetch(location.href, { cache: "no-store" }).then((answer) => answer.status, () => 0);
    if (status === 404) goOnBack();
    else show();
  }

  if (isBack && "gone" in root.dataset) goOnBack();
  else if (isBack) check();
  else if (visit?.type === "navigate") returnToPlace();
  addEventListener("pageshow", ({ persisted }) => persisted && check());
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
    opening.abort();
    const { signal } = opening = new AbortController();
    let link = null;
    try {
      const answer = await fetch(play.href, { headers: { accept: "application/json" }, cache: "no-store" });
      if (answer.status === 404) return location.reload(); // the page then says that it isn't there any more
      if (answer.ok) ({ link } = await answer.json());
    } catch (_) { /* no answer */ }
    if (signal.aborted) return;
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
    const status = await fetch(location.href, { cache: "no-store" }).then((answer) => answer.status, () => 503);
    if (status === 503 || status === 502 || status === 504) setTimeout(retry, RETRY);
    else location.reload();
  }
  addEventListener("DOMContentLoaded", () => {
    if (document.querySelector("[data-retry]")) setTimeout(retry, RETRY);
  });
})();
