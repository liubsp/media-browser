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
  // until the server was asked. (With `visibility` they couldn't take the focus either.)
  const DELETED = "deleted";
  const [visit] = performance.getEntriesByType("navigation");
  const isBack = visit && visit.type === "back_forward";
  const show = () => { root.style.opacity = ""; };

  function goOnBack() {
    root.style.opacity = "0";
    history.back();
    setTimeout(show, 1000); // there was nothing before it
  }

  async function check() {
    try {
      if (!sessionStorage.getItem(DELETED)) return;
    } catch (_) {
      return;
    }
    root.style.opacity = "0";
    const status = await fetch(location.href, { cache: "no-store" }).then((answer) => answer.status, () => 0);
    if (status === 404) goOnBack();
    else show();
  }

  if (isBack && "gone" in root.dataset) goOnBack();
  else if (isBack) check();
  addEventListener("pageshow", ({ persisted }) => persisted && check());
  addEventListener("submit", ({ target }) => {
    try {
      if (target.querySelector("[data-danger]")) sessionStorage.setItem(DELETED, "1");
    } catch (_) { /* then pages kept by the browser show until they are loaded again */ }
  });

  function say(which) {
    const notice = document.querySelector("[data-no-answer]");
    if (!notice) return;
    const words = which && notice.dataset[which];
    notice.textContent = words || "";
    notice.hidden = !words;
  }

  addEventListener("click", async (event) => {
    const play = event.target.closest("[data-play]");
    if (!play || event.button || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    say(null);
    let link = null;
    try {
      const answer = await fetch(play.href, { headers: { accept: "application/json" }, cache: "no-store" });
      if (answer.ok) ({ link } = await answer.json());
    } catch (_) { /* no answer */ }
    if (!link) return say("noAnswer");
    const left = new AbortController();
    const late = setTimeout(() => { left.abort(); say("noPlayer"); }, PLAYER_WAIT);
    const gone = () => { clearTimeout(late); left.abort(); };
    addEventListener("blur", gone, { signal: left.signal });
    addEventListener("pagehide", gone, { signal: left.signal });
    document.addEventListener("visibilitychange", gone, { signal: left.signal });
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
