// SPDX-License-Identifier: AGPL-3.0-only
// Adapted in part from the Lipian Labs website (public/settings.js and src/data/settings.ts),
// Copyright (c) 2026 Lipian Labs, MIT (see NOTICE). Modified by the ERPCraft contributors: the
// docs site's settings, stored together, with the earlier docs settings migrated, 2026-12-11.
//
// ERPCraft's display settings for the docs site (blueprint, run report, landing and settings
// pages). The page wrapper (xtask/src/docs/wrap/) loads it first in every page's <head>, not
// deferred, so the saved settings are attributes on <html> before the page paints: no flash of
// the wrong theme. It holds the one table of settings; erpcraft-settings-form.js builds the form
// from it on the settings page, and erpcraft-page.js runs the contents menu, both through
// window.erpcraftSettings.
//
// The choices are kept in localStorage under one key as {"v": 2, <setting>: <value>, ...}. A value
// that is not one of a setting's choices (an old one, or anything edited by hand) is that
// setting's default. Version 1, the docs site's earlier settings, is migrated once: its themes and
// widths to the nearest new ones, "Font" to "Text font", "Background squares" to Shimmer or Off.
// With JavaScript off none of this runs: the pages show the defaults (Dark, Pixel, Grid) and the
// contents menu in the page above the article.
(function () {
  "use strict";

  var STORAGE_KEY = "erpcraft.docs.settings";
  var VERSION = 2;
  var AUTO = "auto";
  var DARK_QUERY = "(prefers-color-scheme: dark)";

  // Each setting: its key, the attribute it sets on <html> (none: read by erpcraft-page.js), the
  // legend on the settings page, what each choice shows beside it (a theme swatch, the font set's
  // or the text font's letters, or nothing), and its choices: [value, label, note], the first the
  // default. Theme and font set values and notes are the website's (src/data/settings.ts).
  var SETTINGS = [
    {
      key: "theme",
      attr: "data-theme",
      legend: "Colour theme",
      sample: "theme",
      choices: [
        ["dark", "Dark", "Ink and lime"],
        ["light", "Light", "Lime and dark green"],
        ["paper", "Paper", "Paper and ink"],
        ["crimson", "Crimson", "Crimson and cream"],
        ["mint", "Mint", "Pale mint, ink, red accent"],
        ["mono", "Mono", "Black, white, lime accent"],
        [AUTO, "Auto", "Dark or Light, as your device"],
      ],
    },
    {
      key: "fonts",
      attr: "data-fonts",
      legend: "Font set",
      sample: "fonts",
      choices: [
        ["pixel", "Pixel", "Silkscreen + Space Mono"],
        ["techno", "Techno", "Tektur + Chakra Petch"],
        ["wide", "Wide", "Michroma + Oxanium"],
        ["orbital", "Orbital", "Orbitron + Rajdhani"],
        ["zen", "Zen", "Zen Dots + Chakra Petch"],
        ["ace", "Ace", "Bruno Ace + Oxanium"],
      ],
    },
    {
      key: "textFont",
      attr: "data-text-font",
      legend: "Text font",
      sample: "textFont",
      choices: [
        ["set", "Font set's", "The text face of the font set, for body copy"],
        ["atkinson", "Atkinson Hyperlegible", "Made to be told apart letter by letter"],
        ["plex-sans", "IBM Plex Sans", "A plain sans serif"],
        ["plex-serif", "IBM Plex Serif", "A serif for long reading"],
        ["system", "System UI", "Your device's own"],
      ],
    },
    {
      key: "codeFont",
      attr: "data-code-font",
      legend: "Code font",
      choices: [
        ["plex-mono", "IBM Plex Mono", "Monospace, as the rest of IBM Plex"],
        ["jetbrains", "JetBrains Mono", "Monospace with tall letters"],
        ["system", "System monospace", "Your device's own"],
      ],
    },
    {
      key: "textSize",
      attr: "data-text-size",
      legend: "Text size",
      choices: [
        ["medium", "Medium", "16 px"],
        ["small", "Small", "14 px"],
        ["large", "Large", "18 px"],
      ],
    },
    {
      key: "width",
      attr: "data-width",
      legend: "Width",
      choices: [
        ["wide", "Wide", "Up to about 1376 px"],
        ["narrow", "Narrow", "A reading column, about 960 px"],
        ["full", "Full", "The whole window"],
      ],
    },
    {
      key: "corners",
      attr: "data-corners",
      legend: "Corners",
      choices: [
        ["cut", "Cut", "Two opposite corners cut off"],
        ["square", "Square", "Plain rectangles"],
      ],
    },
    {
      key: "backdrop", // erpcraft-backdrop.js draws Shimmer and follows this attribute
      attr: "data-backdrop",
      legend: "Background",
      choices: [
        ["grid", "Grid", "Faint grid lines behind the page"],
        ["shimmer", "Shimmer", "Small squares that glow and fade"],
        ["off", "Off", "A plain page"],
      ],
    },
    {
      key: "ambient",
      attr: "data-ambient",
      legend: "Background motion",
      choices: [
        ["off", "Off", "Nothing moves behind the page"],
        ["drift", "Drift", "A field of faint dots, sliding"],
        ["sweep", "Sweep", "A band of light crossing the page"],
      ],
    },
    {
      key: "contents",
      legend: "Contents open by default",
      choices: [
        ["closed", "No", "Open it with the Contents button"],
        ["open", "Yes", "Open on every page"],
      ],
    },
  ];

  // Version 1's values that have a new name; any other old value is kept if it is still a choice.
  var FROM_VERSION_1 = {
    theme: { system: AUTO, light: "paper", highvis: "light" },
    width: { comfortable: "narrow" },
    backdrop: { on: "shimmer" },
    textFont: { "plex-sans": "set" },
  };

  function find(key) {
    for (var i = 0; i < SETTINGS.length; i += 1) {
      if (SETTINGS[i].key === key) {
        return SETTINGS[i];
      }
    }
    return null;
  }

  function isChoice(setting, value) {
    return setting.choices.some(function (c) { return c[0] === value; });
  }

  function defaults() {
    var result = {};
    SETTINGS.forEach(function (s) { result[s.key] = s.choices[0][0]; });
    return result;
  }

  // Each setting's saved value if it is one of its choices, else its default.
  function valid(saved) {
    var result = defaults();
    SETTINGS.forEach(function (s) {
      if (saved && isChoice(s, saved[s.key])) {
        result[s.key] = saved[s.key];
      }
    });
    return result;
  }

  // Version 1 kept the same keys but for "font", now "textFont", and some values renamed.
  function fromVersion1(old) {
    var renamed = {};
    Object.keys(old).forEach(function (key) { renamed[key] = old[key]; });
    renamed.textFont = old.font;
    Object.keys(FROM_VERSION_1).forEach(function (key) {
      var names = FROM_VERSION_1[key];
      if (Object.prototype.hasOwnProperty.call(names, renamed[key])) {
        renamed[key] = names[renamed[key]];
      }
    });
    return renamed;
  }

  function write(settings) {
    var stored = { v: VERSION };
    SETTINGS.forEach(function (s) { stored[s.key] = settings[s.key]; });
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(stored));
    } catch (err) {
      // Storage blocked: the choice still applies, but only until the page is closed.
    }
  }

  function readStored() {
    var saved = null;
    try {
      saved = JSON.parse(window.localStorage.getItem(STORAGE_KEY) || "null");
    } catch (err) {
      return defaults(); // storage blocked or the value unreadable: the defaults apply
    }
    if (!saved || typeof saved !== "object") {
      return defaults();
    }
    if (saved.v === VERSION) {
      return valid(saved);
    }
    var migrated = valid(fromVersion1(saved));
    write(migrated);
    return migrated;
  }

  // This page's settings: read from storage once, then kept here, so a change made while
  // storage is blocked still keeps the other settings as they were.
  var current = null;

  function copy(settings) {
    var result = {};
    SETTINGS.forEach(function (s) { result[s.key] = settings[s.key]; });
    return result;
  }

  function load() {
    if (!current) {
      current = readStored();
    }
    return copy(current);
  }

  function save(settings) {
    current = copy(settings);
    write(current);
  }

  function prefersDark() {
    return Boolean(window.matchMedia && window.matchMedia(DARK_QUERY).matches);
  }

  // Auto is Dark or Light, as the device, like the website's.
  function attributeValue(setting, value) {
    if (setting.key === "theme" && value === AUTO) {
      return prefersDark() ? "dark" : "light";
    }
    return value;
  }

  function apply(settings) {
    var root = document.documentElement;
    root.classList.add("k-js");
    SETTINGS.forEach(function (s) {
      if (s.attr) {
        root.setAttribute(s.attr, attributeValue(s, settings[s.key]));
      }
    });
  }

  // ---- The contents menu: open on this page or not ------------------------------------------
  // The page starts with the "Contents open by default" setting; the Contents button, the
  // menu's Close button and Escape (erpcraft-page.js) change this page only.

  function isMenuOpen() {
    return document.documentElement.getAttribute("data-contents") === "open";
  }

  function setMenu(open) {
    document.documentElement.setAttribute("data-contents", open ? "open" : "closed");
    var buttons = document.querySelectorAll(".k-contents-button");
    Array.prototype.forEach.call(buttons, function (b) {
      b.setAttribute("aria-expanded", String(open));
    });
  }

  // ---- Changing a setting (the settings page) -----------------------------------------------

  function update(key, value) {
    var setting = find(key);
    if (!setting || !isChoice(setting, value)) {
      return;
    }
    var settings = load();
    settings[key] = value;
    save(settings);
    apply(settings);
    if (key === "contents") {
      setMenu(value === "open");
    }
  }

  function reset() {
    save(defaults());
    apply(defaults());
    setMenu(defaults().contents === "open");
  }

  window.erpcraftSettings = {
    list: SETTINGS,
    load: load,
    update: update,
    reset: reset,
    isMenuOpen: isMenuOpen,
    setMenu: setMenu,
  };

  // ---- Start: before the page paints ------------------------------------------------------

  apply(load());
  document.documentElement.setAttribute("data-contents", load().contents);
  if (window.matchMedia) {
    var dark = window.matchMedia(DARK_QUERY);
    if (dark.addEventListener) {
      dark.addEventListener("change", function () { apply(load()); });
    }
  }
})();
