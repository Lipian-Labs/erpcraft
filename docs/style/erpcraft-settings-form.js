// SPDX-License-Identifier: AGPL-3.0-only
// Adapted from the Lipian Labs website (src/components/SettingsPanel.astro), Copyright (c) 2026
// Lipian Labs, MIT (see NOTICE). Modified by the ERPCraft contributors: built in the page by
// script from erpcraft-theme.js's table, as a form on the settings page, 2026-12-11.
//
// ERPCraft's docs site: the settings form. Loaded with `defer` on every page; it does something
// only on the settings page, which has an empty #erpcraft-settings for it. Each setting is a
// group of radio buttons drawn as rows, as in the website's settings panel: a caption, then one
// row per choice with its label and a note, and for the theme a swatch of its colours and for the
// fonts their letters, each shown in its own theme or face. Tab moves between the groups and the
// arrow keys change the choice. A change applies at once and is kept by erpcraft-theme.js.
(function () {
  "use strict";

  var settings = window.erpcraftSettings;
  var container = document.getElementById("erpcraft-settings");
  if (!settings || !container) {
    return;
  }

  var SAMPLE_LETTERS = "Aa";

  // What a choice shows beside its label: the theme's own colours, or letters in the face it
  // picks. Hidden from screen readers: the label says it.
  function sample(setting, value) {
    if (!setting.sample) {
      return null;
    }
    var span = document.createElement("span");
    span.className = "k-choice__sample";
    span.setAttribute("aria-hidden", "true");
    if (setting.sample === "theme") {
      span.classList.add("k-choice__sample--swatch");
      if (value === "auto") {
        span.classList.add("k-choice__sample--auto");
      } else {
        span.setAttribute("data-theme", value);
      }
    } else if (setting.sample === "fonts") {
      span.setAttribute("data-fonts", value);
      span.textContent = SAMPLE_LETTERS;
    } else {
      span.setAttribute("data-sample-font", value);
      span.textContent = SAMPLE_LETTERS;
    }
    return span;
  }

  function text(className, words) {
    var span = document.createElement("span");
    span.className = className;
    span.textContent = words;
    return span;
  }

  // One row: the whole row is the radio button's label; the button itself lies over it, unseen,
  // so the row takes the clicks and the button the keyboard.
  function buildChoice(setting, choice, chosen) {
    var input = document.createElement("input");
    input.type = "radio";
    input.name = setting.key;
    input.id = "erpcraft-" + setting.key + "-" + choice[0];
    input.value = choice[0];
    input.checked = chosen === choice[0];
    input.addEventListener("change", function () { settings.update(setting.key, choice[0]); });
    var row = document.createElement("label");
    row.className = setting.sample ? "k-choice" : "k-choice k-choice--plain";
    row.appendChild(input);
    var shown = sample(setting, choice[0]);
    if (shown) {
      row.appendChild(shown);
    }
    row.appendChild(text("k-choice__label", choice[1]));
    row.appendChild(text("k-choice__note", choice[2]));
    return row;
  }

  function buildGroup(setting, chosen) {
    var fieldset = document.createElement("fieldset");
    fieldset.className = "k-settings-group";
    fieldset.id = "k-setting-" + setting.key;
    var legend = document.createElement("legend");
    legend.textContent = setting.legend;
    fieldset.appendChild(legend);
    var choices = document.createElement("div");
    choices.className = "k-settings-choices";
    setting.choices.forEach(function (choice) {
      choices.appendChild(buildChoice(setting, choice, chosen[setting.key]));
    });
    fieldset.appendChild(choices);
    return fieldset;
  }

  // Ticks the saved choice in every group, after a reset.
  function syncControls() {
    var chosen = settings.load();
    var inputs = container.querySelectorAll("input[type=radio]");
    Array.prototype.forEach.call(inputs, function (input) {
      input.checked = chosen[input.name] === input.value;
    });
  }

  function buildReset() {
    var reset = document.createElement("button");
    reset.type = "button";
    reset.id = "k-setting-reset";
    reset.className = "erpcraft-button";
    reset.textContent = "Reset to defaults";
    reset.addEventListener("click", function () {
      settings.reset();
      syncControls();
    });
    return reset;
  }

  function buildForm() {
    var chosen = settings.load();
    var form = document.createElement("form");
    form.className = "erpcraft-settings-form";
    form.addEventListener("submit", function (event) { event.preventDefault(); });
    settings.list.forEach(function (s) { form.appendChild(buildGroup(s, chosen)); });
    form.appendChild(buildReset());
    container.appendChild(form);
  }

  buildForm();
})();
