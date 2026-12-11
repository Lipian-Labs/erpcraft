// SPDX-License-Identifier: AGPL-3.0-only
// ERPCraft's docs site: how the chrome behaves on every page. Loaded with `defer`, first of the
// deferred scripts, so it runs as soon as the page is parsed and never waits for Motion. It wires
// the contents menu (the header's Contents button, its Close button and Escape), looks after the
// region that scrolls under the header (scrolling keys, its position on Back and Forward),
// highlights the menu entry of the section being read, colours Lean code and puts a Copy button on
// each code block. erpcraft-theme.js, in <head>, has already applied the settings and gives the
// menu's state through window.erpcraftSettings.
// With JavaScript off none of this runs: the contents sit in the page above the article and the
// document itself scrolls under the header.
(function () {
  "use strict";

  var SPY_OFFSET_PX = 120;
  var SCROLL_STATE_KEY = "erpcraftScroll";
  var SAVE_SCROLL_MS = 150;
  var SCROLL_KEYS = ["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"];
  var COPIED_MS = 1500;

  var settings = window.erpcraftSettings;

  function each(selector, fn) {
    Array.prototype.forEach.call(document.querySelectorAll(selector), fn);
  }

  // ---- The contents menu --------------------------------------------------------------------

  function focusButton() {
    var button = document.querySelector(".k-contents-button");
    if (button) { button.focus(); }
  }

  // The open menu floats over the page; after a link is followed it closes whenever it would
  // cover the article's text, at any width or layout setting.
  function menuCoversArticle() {
    var menu = document.getElementById("k-sidebar");
    var article = document.querySelector(".k-article") || document.getElementById("k-main");
    if (!menu || !article) { return true; }
    return menu.getBoundingClientRect().right > article.getBoundingClientRect().left;
  }

  function wireMenu() {
    var setMenu = settings.setMenu;
    var isOpen = settings.isMenuOpen;
    setMenu(isOpen());
    each(".k-contents-button", function (b) {
      b.addEventListener("click", function () { setMenu(!isOpen()); });
    });
    each(".k-sidebar-close", function (b) {
      b.addEventListener("click", function () { setMenu(false); focusButton(); });
    });
    each(".k-sidebar a", function (a) {
      a.addEventListener("click", function () {
        if (menuCoversArticle()) { setMenu(false); }
      });
    });
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && isOpen()) {
        setMenu(false);
        focusButton();
      }
    });
  }

  // ---- The scroll region ------------------------------------------------------------------
  // With this script on, erpcraft-scroll.css makes #k-scroll (everything under the header) scroll
  // in place of the document. A browser scrolls the document by itself for the keyboard and on
  // Back and Forward, but not a region, so both are done here.

  function scrollRegion() {
    return document.getElementById("k-scroll");
  }

  // Scrolling keys go to the focused element's scroll area. When the focus is outside the region
  // (nowhere yet, as on a new page, or in the header) the region takes it as the key goes down,
  // and the browser then scrolls it as it would the document. Space on a button presses it.
  function sendKeysTo(region) {
    document.addEventListener("keydown", function (event) {
      var active = document.activeElement || document.body;
      if (event.ctrlKey || event.altKey || event.metaKey || region.contains(active)) { return; }
      var isSpace = event.key === " " && active.tagName !== "BUTTON";
      if (isSpace || SCROLL_KEYS.indexOf(event.key) >= 0) {
        region.focus({ preventScroll: true });
      }
    });
  }

  function savedScroll(state) {
    var isSaved = state && typeof state[SCROLL_STATE_KEY] === "number";
    return isSaved ? state[SCROLL_STATE_KEY] : null;
  }

  // The region's position is kept in this history entry's state, next to anything already there.
  function saveScroll(region) {
    var state = {};
    var old = window.history.state;
    if (old && typeof old === "object") {
      Object.keys(old).forEach(function (key) { state[key] = old[key]; });
    }
    state[SCROLL_STATE_KEY] = region.scrollTop;
    try {
      window.history.replaceState(state, "");
    } catch (err) {
      // The browser refused (a sandboxed page): Back and Forward then open the page at its top.
    }
  }

  // Back, Forward and Reload open the page where it was left. The position is set again once
  // images, fonts and maths have loaded and the page has its full height, unless it has moved.
  function restoreScroll(region) {
    var wanted = savedScroll(window.history.state);
    if (wanted === null) {
      saveScroll(region);
      return;
    }
    region.scrollTop = wanted;
    var reached = region.scrollTop;
    window.addEventListener("load", function () {
      if (region.scrollTop === reached) { region.scrollTop = wanted; }
    });
  }

  // Back within a page (after a contents link) returns to where the link was followed.
  function rememberScroll(region) {
    var timer = null;
    restoreScroll(region);
    region.addEventListener("scroll", function () {
      window.clearTimeout(timer);
      timer = window.setTimeout(function () { saveScroll(region); }, SAVE_SCROLL_MS);
    }, { passive: true });
    window.addEventListener("pagehide", function () { saveScroll(region); });
    // A link within the page makes a new history entry without leaving the page, so pagehide
    // does not run: save into the entry being left before the browser moves on, and drop the
    // pending save, which would otherwise write this position into the new entry.
    document.addEventListener("click", function (event) {
      var target = event.target;
      if (!target || !target.closest || !target.closest("a[href]")) { return; }
      window.clearTimeout(timer);
      saveScroll(region);
    }, true);
    window.addEventListener("popstate", function (event) {
      var top = savedScroll(event.state);
      if (top !== null) { region.scrollTop = top; }
    });
  }

  function wireScrollRegion() {
    var region = scrollRegion();
    if (!region) { return; }
    sendKeysTo(region);
    rememberScroll(region);
  }

  // ---- Sidebar: highlight the section being read --------------------------------------------

  function sectionLinks() {
    var links = [];
    each(".k-sidebar a[href^='#']", function (a) {
      var target = document.getElementById(decodeURIComponent(a.getAttribute("href").slice(1)));
      if (target) { links.push({ link: a, target: target }); }
    });
    return links;
  }

  function scrollSpy() {
    var links = sectionLinks();
    if (!links.length) { return; }
    var pending = false;
    function mark() {
      pending = false;
      var active = links[0];
      links.forEach(function (entry) {
        if (entry.target.getBoundingClientRect().top <= SPY_OFFSET_PX) { active = entry; }
      });
      links.forEach(function (entry) {
        entry.link.classList.toggle("is-active", entry === active);
      });
    }
    // The region scrolls on a screen; the document does when the region is not in use.
    [scrollRegion(), window].forEach(function (scrolled) {
      if (!scrolled) { return; }
      scrolled.addEventListener("scroll", function () {
        if (!pending) { pending = true; window.requestAnimationFrame(mark); }
      }, { passive: true });
    });
    mark();
  }

  // ---- Lean blocks: Pandoc has no Lean grammar, so tokens are marked here ------------------
  // A small tokenizer for statements (not a full Lean lexer): comments, strings, numbers,
  // keywords and operators get Pandoc's class names, so erpcraft-code.css colours them like the
  // rest.

  var LEAN_KEYWORDS = ("theorem lemma def abbrev structure inductive class instance where by " +
    "fun let have show from match with if then else do namespace section end open import " +
    "variable universe deriving at in Type Prop Sort").split(" ");
  // Groups: 1 comment, 2 string, 3 number, 4 identifier or keyword, 5 operator.
  var LEAN_TOKEN =
    /(--[^\n]*|\/-[\s\S]*?-\/)|("(?:[^"\\]|\\.)*")|(\b\d+(?:\.\d+)?\b)|([A-Za-z_][A-Za-z0-9_'.!?]*)|([∀∃↔→←∧∨¬≤≥≠<>=+*\/%|&:-]+|λ)/g;

  function escapeHtml(text) {
    return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  }

  function leanSpan(match, comment, string, number, word, operator) {
    var cls = null;
    if (comment) { cls = "co"; } else if (string) { cls = "st"; } else if (number) { cls = "dv"; }
    else if (operator) { cls = "op"; }
    else if (LEAN_KEYWORDS.indexOf(word) >= 0) { cls = "kw"; }
    var text = escapeHtml(match);
    return cls ? '<span class="' + cls + '">' + text + "</span>" : text;
  }

  function highlightLean() {
    each(".k-article pre.lean > code, .k-article pre > code.lean", function (code) {
      var source = code.textContent;
      var out = "";
      var last = 0;
      source.replace(LEAN_TOKEN, function (match) {
        var offset = arguments[arguments.length - 2];
        out += escapeHtml(source.slice(last, offset)) + leanSpan.apply(null, arguments);
        last = offset + match.length;
        return match;
      });
      code.innerHTML = out + escapeHtml(source.slice(last));
    });
  }

  // ---- Code blocks: a Copy button on each -------------------------------------------------
  // The button goes on the box around the <pre> (Quarto's div.sourceCode, or a div.k-code made
  // here), not in the <pre>, so it floats over the corner and does not scroll with the code
  // (erpcraft-code.css). The box is marked while its code is scrolled sideways: on touch screens
  // the button then steps aside.

  function copyText(text, done) {
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(text).then(done, function () { done(false); });
      return;
    }
    var area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    var ok = document.execCommand("copy");
    document.body.removeChild(area);
    done(ok);
  }

  function boxOf(pre) {
    var box = pre.parentElement;
    if (box.classList.contains("sourceCode")) { return box; }
    box = document.createElement("div");
    box.className = "k-code";
    pre.parentElement.insertBefore(box, pre);
    box.appendChild(pre);
    return box;
  }

  function addCopyButton(pre) {
    var box = boxOf(pre);
    var button = document.createElement("button");
    button.type = "button";
    button.className = "k-copy";
    button.textContent = "Copy";
    button.setAttribute("aria-label", "Copy this code");
    button.addEventListener("click", function () {
      copyText(pre.innerText, function (ok) {
        button.textContent = ok === false ? "Failed" : "Copied";
        window.setTimeout(function () { button.textContent = "Copy"; }, COPIED_MS);
      });
    });
    box.appendChild(button);
    pre.addEventListener("scroll", function () {
      box.classList.toggle("is-scrolled", pre.scrollLeft > 0);
    }, { passive: true });
    // On a touch screen a tap on the code puts the button away and the next brings it back
    // (erpcraft-code.css), for a first line that ends under it and is too short to scroll.
    pre.addEventListener("click", function () {
      box.classList.toggle("is-tucked");
    });
  }

  function copyButtons() {
    each(".k-article pre", function (pre) {
      if (pre.closest(".modal-content, .dep-modal-content")) { return; }
      addCopyButton(pre);
    });
  }

  // ---- Start --------------------------------------------------------------------------------
  // A deferred script runs once the page is parsed. Without erpcraft-theme.js (it failed to
  // load) there is no menu state to follow, and the menu stays where the no-script styles put it.

  if (settings) {
    wireMenu();
  }
  wireScrollRegion();
  scrollSpy();
  highlightLean();
  copyButtons();
})();
