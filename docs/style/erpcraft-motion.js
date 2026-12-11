// SPDX-License-Identifier: AGPL-3.0-only
// ERPCraft's docs site: the animations, made with Motion (vendor/motion/, MIT), which defines the
// global `Motion`. Loaded with `defer` after it, on every page.
//
// Nothing here is needed to read or use a page. If Motion did not load, if the reader asked for
// reduced motion, or with JavaScript off, every element is simply where it ends up, at once. So
// each animation runs *from* an offset *to* the element's own resting style, and none hides
// anything before it starts. The reader's choice is followed while the page is open: turning
// reduced motion on finishes what is moving and starts nothing more; turning it off again lets
// the next animation play.
(function () {
  "use strict";

  var motion = window.Motion;
  if (!motion || !motion.animate) {
    return;
  }

  var REDUCED = "(prefers-reduced-motion: reduce)";
  var reducedMotion = window.matchMedia ? window.matchMedia(REDUCED) : null;
  var isStill = Boolean(reducedMotion && reducedMotion.matches);
  var running = [];

  // Every animation goes through here: none starts while the reader wants reduced motion, and
  // those under way are kept so they can be finished if the reader asks for it meanwhile.
  function play(target, keyframes, options) {
    if (isStill) {
      return null;
    }
    var controls = motion.animate(target, keyframes, options);
    running.push(controls);
    controls.then(function () {
      forget(controls);
    });
    return controls;
  }

  function forget(controls) {
    running = running.filter(function (other) { return other !== controls; });
  }

  // Stops an animation where it is. Motion does not finish a stopped animation, so it is taken
  // off the list here: otherwise every pointer move would leave one behind.
  function halt(controls) {
    controls.stop();
    forget(controls);
  }

  // Ends every animation at its resting style.
  function settle() {
    running.splice(0).forEach(function (controls) { controls.complete(); });
  }

  if (reducedMotion && reducedMotion.addEventListener) {
    reducedMotion.addEventListener("change", function (event) {
      isStill = event.matches;
      if (isStill) {
        settle();
      }
    });
  }

  var SPRING = { type: "spring", stiffness: 420, damping: 36 };
  var GLOW_SPRING = { type: "spring", stiffness: 170, damping: 22 };
  var STEP = 0.035; // seconds between one item of a group and the next
  var RISE = 8; // px an item travels as it appears

  function all(selector) {
    return Array.prototype.slice.call(document.querySelectorAll(selector));
  }

  // A group of items appearing one after the other.
  function cascade(items, axis) {
    if (!items.length) {
      return;
    }
    var from = { opacity: [0, 1] };
    from[axis] = [axis === "x" ? -RISE : RISE, 0];
    play(items, from, { duration: 0.28, delay: motion.stagger(STEP), ease: "easeOut" });
  }

  // The contents menu slides in from the left edge when it opens, then its entries follow.
  // erpcraft-theme.js opens it by setting data-contents="open" on <html>; closing hides it at
  // once, as before, so focus never stays in a menu that is still leaving.
  function contentsMenu() {
    var root = document.documentElement;
    var menu = document.getElementById("k-sidebar");
    if (!menu || !window.MutationObserver) {
      return;
    }
    var wasOpen = root.getAttribute("data-contents") === "open";
    new MutationObserver(function () {
      var isOpen = root.getAttribute("data-contents") === "open";
      if (isOpen && !wasOpen) {
        play(menu, { x: [-24, 0], opacity: [0, 1] }, SPRING);
        cascade(all("#k-sidebar .k-toc > li"), "x");
      }
      wasOpen = isOpen;
    }).observe(root, { attributes: true, attributeFilter: ["data-contents"] });
  }

  // The landing page's cards, and the run facts chips once their band is on screen.
  function pageGroups() {
    cascade(all(".k-page-list > li"), "y");
    if (motion.inView) {
      motion.inView(".k-ticker", function () {
        cascade(all(".k-ticker .k-chip"), "y");
      });
    }
  }

  // Code blocks: the brighter patch of the square matrix (erpcraft-code.css) follows the pointer
  // on a spring, so it trails and settles instead of sticking to the cursor, and fades in and
  // out as the pointer enters and leaves. Positions are relative to the block's box, which does
  // not scroll (the <pre> inside it does).
  function codeGlow() {
    if (window.matchMedia("(hover: none)").matches) {
      return;
    }
    all(".k-article div.sourceCode, .k-article div.k-code").forEach(function (box) {
      var seen = false;
      var position = null;
      function follow(event) {
        var rect = box.getBoundingClientRect();
        var to = {
          "--k-glow-x": event.clientX - rect.left + "px",
          "--k-glow-y": event.clientY - rect.top + "px",
        };
        // One spring at a time, and each starts from where Motion last put the patch.
        if (position) {
          halt(position);
        }
        // The first position is taken at once, through Motion so that the next spring starts
        // from it: the patch fades in where the pointer is, and never travels from where it was
        // left on an earlier visit.
        position = play(box, to, seen ? GLOW_SPRING : { duration: 0 });
        seen = true;
      }
      box.addEventListener("pointerenter", function (event) {
        seen = false;
        follow(event);
        play(box, { "--k-glow-on": 1 }, { duration: 0.2 });
      });
      box.addEventListener("pointermove", follow);
      box.addEventListener("pointerleave", function () {
        // With reduced motion turned on since the pointer came in, it is put out at once: through
        // Motion all the same, so that the next fade in starts from what Motion last wrote.
        if (!play(box, { "--k-glow-on": 0 }, { duration: 0.35 })) {
          motion.animate(box, { "--k-glow-on": 0 }, { duration: 0 });
        }
      });
    });
  }

  function start() {
    contentsMenu();
    pageGroups();
    codeGlow();
  }

  // erpcraft-theme.js wraps the code blocks as soon as the page is parsed, before any deferred
  // script runs, so they are there by now; waiting for DOMContentLoaded keeps this off the
  // parser's path all the same.
  if (document.readyState === "complete") {
    start();
  } else {
    document.addEventListener("DOMContentLoaded", start);
  }
})();
