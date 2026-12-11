// SPDX-License-Identifier: AGPL-3.0-only
// ERPCraft's docs site: the Shimmer background, a field of small squares in faint shades of the
// theme's ink, a few of which slowly brighten and dim at random so the field twinkles. Loaded with
// `defer` on every page; erpcraft-backdrop.css places the canvas behind the page.
//
// It is decoration: one <canvas aria-hidden="true">, no node per square, and nothing waits for
// it. The setting "Background" (erpcraft-theme.js) is data-backdrop on <html>: "shimmer" makes
// the canvas; "grid" (CSS only) and "off" remove it and stop the timer. With reduced motion the
// squares stay and the twinkling stops, followed while the page is open. With JavaScript off there
// is no canvas.
//
// The squares are drawn once, then a slow timer (not every frame) redraws only the few that are
// changing, and not at all while the tab is hidden. The canvas is transparent between and under
// the squares: each is the theme's --k-tile (its ink, erpcraft-themes.css) at a strength from 0 to
// --k-tile-peak, over the page colour on <html>.
(function () {
  "use strict";

  var ATTR = "data-backdrop";
  var WANTED = "shimmer";
  var THEME_ATTR = "data-theme";
  var TILE_VAR = "--k-tile";
  var PEAK_VAR = "--k-tile-peak";
  var PEAK_FALLBACK = 0.16; // without erpcraft-themes.css's value
  var REDUCED = "(prefers-reduced-motion: reduce)";
  var FORCED_COLORS = "(forced-colors: active)";

  var TILE_PX = 7; // a square's side
  var PITCH_PX = 8; // a square and its 1px gap: the grid of the code blocks' matrix
  var SHADES = 4; // how many resting shades the field has
  var SHADE_MIN = 0.1; // the faintest resting square, as a share of the peak
  var SHADE_MAX = 0.4; // the strongest resting square; a twinkle reaches the peak
  var TICK_MS = 100; // the timer: ten redraws of the changing squares a second
  var TWINKLE_MS = 1600; // one square brightening and dimming back
  var STARTS_PER_TILE = 0.002; // share of the squares that start to twinkle at each tick
  var RESIZE_MS = 150; // wait for the window to stop changing size before redrawing

  var root = document.documentElement;
  var reducedMotion = window.matchMedia ? window.matchMedia(REDUCED) : null;
  var forcedColors = window.matchMedia ? window.matchMedia(FORCED_COLORS) : null;

  var canvas = null;
  var context = null;
  var grid = null; // { cols, rows, tile, pitch } in device pixels
  var peak = PEAK_FALLBACK; // the theme's --k-tile-peak: the strongest a square gets
  var twinkles = []; // { col, row, start }
  var owed = 0; // twinkles due but not yet started: the share is under one a tick on a phone
  var timer = null;
  var resizeTimer = null;
  var drawnLook = null; // the setting and theme the field was last drawn for

  function isWanted() {
    var isPlain = Boolean(forcedColors && forcedColors.matches);
    return root.getAttribute(ATTR) === WANTED && !isPlain;
  }

  function look() {
    return root.getAttribute(ATTR) + " " + root.getAttribute(THEME_ATTR);
  }

  function isStill() {
    return Boolean(reducedMotion && reducedMotion.matches);
  }

  // A square's resting shade, from its place alone: the field is the same after every redraw, so
  // resizing the window or changing the theme does not reshuffle it.
  function restingShade(col, row) {
    var hash = Math.imul(col, 374761393) + Math.imul(row, 668265263);
    hash = Math.imul(hash ^ (hash >>> 13), 1274126177);
    var step = ((hash ^ (hash >>> 16)) >>> 0) % SHADES;
    return SHADE_MIN + (SHADE_MAX - SHADE_MIN) * (step / (SHADES - 1));
  }

  // Clears the square first: the canvas is transparent, so a fainter shade cannot paint over a
  // stronger one.
  function drawTile(col, row, shade) {
    var x = col * grid.pitch;
    var y = row * grid.pitch;
    context.clearRect(x, y, grid.tile, grid.tile);
    context.globalAlpha = shade * peak;
    context.fillRect(x, y, grid.tile, grid.tile);
  }

  // The canvas has one pixel per device pixel and the squares are whole pixels, so they are
  // crisp at every zoom and screen density.
  function measure() {
    var ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(window.innerWidth * ratio);
    canvas.height = Math.round(window.innerHeight * ratio);
    var pitch = Math.max(2, Math.round(PITCH_PX * ratio));
    var gap = Math.max(1, Math.round((PITCH_PX - TILE_PX) * ratio));
    grid = {
      cols: Math.ceil(canvas.width / pitch),
      rows: Math.ceil(canvas.height / pitch),
      tile: pitch - gap,
      pitch: pitch,
    };
  }

  // The theme's strongest square, a number from 0 to 1.
  function readPeak(style) {
    var value = parseFloat(style.getPropertyValue(PEAK_VAR));
    return value >= 0 && value <= 1 ? value : PEAK_FALLBACK;
  }

  // The whole field at rest, in this theme's colour. Setting the canvas size (measure) has
  // already cleared it and reset the context.
  function drawField() {
    measure();
    twinkles = [];
    owed = 0;
    var style = window.getComputedStyle(root);
    var colour = style.getPropertyValue(TILE_VAR).trim();
    peak = readPeak(style);
    // Without erpcraft-themes.css there is no colour: clear squares then, not the canvas's black.
    context.fillStyle = colour || "transparent";
    for (var row = 0; row < grid.rows; row += 1) {
      for (var col = 0; col < grid.cols; col += 1) {
        drawTile(col, row, restingShade(col, row));
      }
    }
  }

  function startTwinkles(now) {
    owed += grid.cols * grid.rows * STARTS_PER_TILE;
    while (owed >= 1) {
      owed -= 1;
      twinkles.push({
        col: Math.floor(Math.random() * grid.cols),
        row: Math.floor(Math.random() * grid.rows),
        start: now,
      });
    }
  }

  // One step of the shimmer: each twinkling square is redrawn a little further along its rise
  // and fall (half a sine wave, so it eases at both ends), and those that are done go back to
  // their resting shade and leave the list.
  function tick() {
    var now = Date.now();
    twinkles = twinkles.filter(function (twinkle) {
      var progress = (now - twinkle.start) / TWINKLE_MS;
      var rest = restingShade(twinkle.col, twinkle.row);
      var isDone = progress >= 1;
      var lift = isDone ? 0 : Math.sin(Math.PI * progress);
      drawTile(twinkle.col, twinkle.row, rest + (1 - rest) * lift);
      return !isDone;
    });
    startTwinkles(now);
  }

  // The timer runs only while there is something to see move: a canvas, a visible tab, and a
  // reader who has not asked for reduced motion.
  function schedule() {
    var shouldRun = Boolean(canvas) && !document.hidden && !isStill();
    if (shouldRun && timer === null) {
      timer = window.setInterval(tick, TICK_MS);
    } else if (!shouldRun && timer !== null) {
      window.clearInterval(timer);
      timer = null;
    }
  }

  function mount() {
    var made = document.createElement("canvas");
    var made2d = made.getContext ? made.getContext("2d") : null;
    if (!made2d) {
      return; // no canvas support: no backdrop
    }
    made.className = "k-backdrop";
    made.setAttribute("aria-hidden", "true");
    document.body.appendChild(made);
    canvas = made;
    context = made2d;
  }

  function unmount() {
    canvas.parentNode.removeChild(canvas);
    canvas = null;
    context = null;
    grid = null;
    twinkles = [];
  }

  // Brings the backdrop in line with the setting, the theme, the window's size and the reader's
  // motion setting: called at the start and whenever one of them changes. Redrawing the field
  // also puts every twinkling square back at rest, which is what reduced motion asks for.
  function refresh() {
    if (isWanted() && !canvas) {
      mount();
    } else if (!isWanted() && canvas) {
      unmount();
    }
    if (canvas) {
      drawField();
    }
    drawnLook = look();
    schedule();
  }

  // erpcraft-theme.js sets its attributes again on every change of any setting; only a new value
  // of these two is a reason to redraw.
  function onAttributes() {
    if (look() !== drawnLook) {
      refresh();
    }
  }

  function onResize() {
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(refresh, RESIZE_MS);
  }

  function start() {
    refresh();
    // erpcraft-theme.js changes the setting and the theme by setting these on <html>.
    if (window.MutationObserver) {
      new MutationObserver(onAttributes).observe(root, {
        attributes: true,
        attributeFilter: [ATTR, THEME_ATTR],
      });
    }
    window.addEventListener("resize", onResize);
    document.addEventListener("visibilitychange", schedule);
    [reducedMotion, forcedColors].forEach(function (query) {
      if (query && query.addEventListener) {
        query.addEventListener("change", refresh);
      }
    });
  }

  start();
})();
