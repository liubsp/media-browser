// The question before deleting, which must never be answered by a slip.
//
//   data-danger on the button that deletes, one to a page. The server sends it switched off, as type="button" with
//               aria-disabled="true": without this script it does nothing, yet the focus can reach it. It comes on when
//               the question was in sight for a second, and goes off again, with the focus back on data-start, when the
//               page is left or hidden, the screen slept or turned, or anything on the page changed. A press that
//               begins too early doesn't count and starts the second anew. Once pressed, the form carries
//               data-sending until it is replaced.

(() => {
  "use strict";

  const LATE = 1000; // ms for which the question must be in sight before Delete comes on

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
    if (document.activeElement === button && start && start.getClientRects().length) start.focus({ preventScroll: true });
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

  addEventListener("resize", switchOff);
  new MutationObserver(switchOff).observe(document.body, {
    childList: true, characterData: true, subtree: true,
    attributes: true, attributeFilter: ["hidden", "disabled", "href", "value"],
  });
  switchOff();
})();
