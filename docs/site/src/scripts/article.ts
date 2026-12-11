// SPDX-License-Identifier: AGPL-3.0-only
// What a docs page does beyond the website's shell: folds the contents menu on a narrow window,
// marks the menu entry of the section being read, keeps the page's place on Back and Forward,
// colours Lean code and puts a Copy button on each code block. The shell's settings.js already
// scrolls the page (.page, [data-page]) with the keyboard. Without scripts none of this runs: the
// contents stay open and code is plain.

const NARROW = window.matchMedia("(max-width: 63.99rem)");
const READING_OFFSET_PX = 96;
const SCROLL_STATE_KEY = "erpcraftScroll";
const SAVE_SCROLL_MS = 150;
const COPIED_MS = 1500;

const page = document.querySelector<HTMLElement>("[data-page]");
const contents = document.querySelector<HTMLDetailsElement>("[data-contents]");

// ---- The contents menu -----------------------------------------------------------------------

function foldContents(): void {
  if (!contents) {
    return;
  }
  contents.open = !NARROW.matches;
  NARROW.addEventListener("change", () => {
    contents.open = !NARROW.matches;
  });
  // On a narrow window the open menu stands above the article: fold it once a link is followed.
  contents.addEventListener("click", (event) => {
    if (NARROW.matches && event.target instanceof Element && event.target.closest("a[href]")) {
      contents.open = false;
    }
  });
}

/** Marks the entry of the section whose heading was scrolled past last. */
function markReading(): void {
  if (!contents || !page) {
    return;
  }
  const entries = [...contents.querySelectorAll<HTMLAnchorElement>("a[href^='#']")].flatMap((link) => {
    const target = document.getElementById(decodeURIComponent(link.hash.slice(1)));
    return target ? [{ link, target }] : [];
  });
  if (entries.length === 0) {
    return;
  }
  let isPending = false;
  const mark = () => {
    isPending = false;
    const top = page.getBoundingClientRect().top + READING_OFFSET_PX;
    const passed = entries.filter((entry) => entry.target.getBoundingClientRect().top <= top);
    const reading = passed.at(-1) ?? entries[0];
    entries.forEach((entry) => entry.link.classList.toggle("is-reading", entry === reading));
  };
  page.addEventListener(
    "scroll",
    () => {
      if (!isPending) {
        isPending = true;
        window.requestAnimationFrame(mark);
      }
    },
    { passive: true },
  );
  mark();
}

// ---- The page's place on Back, Forward and Reload --------------------------------------------
// The shell scrolls .page, not the document, and browsers restore only the document's place.

function savedPlace(state: unknown): number | null {
  if (state && typeof state === "object" && SCROLL_STATE_KEY in state) {
    const place = (state as Record<string, unknown>)[SCROLL_STATE_KEY];
    return typeof place === "number" ? place : null;
  }
  return null;
}

function savePlace(region: HTMLElement): void {
  const old: unknown = window.history.state;
  const state = old && typeof old === "object" ? { ...old } : {};
  try {
    window.history.replaceState({ ...state, [SCROLL_STATE_KEY]: region.scrollTop }, "");
  } catch (cause) {
    // The browser refused (a sandboxed page): Back and Forward then open the page at its top.
    console.warn("The page's place could not be kept for Back and Forward.", cause);
  }
}

function keepPlace(): void {
  if (!page) {
    return;
  }
  const wanted = savedPlace(window.history.state);
  if (wanted !== null) {
    page.scrollTop = wanted;
    const reached = page.scrollTop;
    // Images, fonts and mathematics may still change the page's height: set it again once loaded.
    window.addEventListener("load", () => {
      if (page.scrollTop === reached) {
        page.scrollTop = wanted;
      }
    });
  }
  let timer = 0;
  page.addEventListener(
    "scroll",
    () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => savePlace(page), SAVE_SCROLL_MS);
    },
    { passive: true },
  );
  window.addEventListener("pagehide", () => savePlace(page));
  // A link within the page makes a new history entry without leaving it: save into the entry
  // being left, and drop the pending save, which would write this place into the new one.
  document.addEventListener(
    "click",
    (event) => {
      if (event.target instanceof Element && event.target.closest("a[href]")) {
        window.clearTimeout(timer);
        savePlace(page);
      }
    },
    true,
  );
  window.addEventListener("popstate", (event) => {
    const place = savedPlace(event.state);
    if (place !== null) {
      page.scrollTop = place;
    }
  });
}

// ---- Lean code: Pandoc has no Lean grammar, so tokens are marked here -------------------------
// A small tokenizer for statements, not a full Lean lexer: comments, strings, numbers, keywords
// and operators get Pandoc's class names, so erpcraft-code.css colours them like the rest.

const LEAN_KEYWORDS = new Set(
  (
    "theorem lemma def abbrev structure inductive class instance where by fun let have show from " +
    "match with if then else do namespace section end open import variable universe deriving at " +
    "in Type Prop Sort"
  ).split(" "),
);
// Groups: 1 comment, 2 string, 3 number, 4 identifier or keyword, 5 operator.
const LEAN_TOKEN =
  /(--[^\n]*|\/-[\s\S]*?-\/)|("(?:[^"\\]|\\.)*")|(\b\d+(?:\.\d+)?\b)|([A-Za-z_][A-Za-z0-9_'.!?]*)|([∀∃↔→←∧∨¬≤≥≠<>=+*/%|&:-]+|λ)/g;

function leanClass(match: RegExpExecArray): string | null {
  const [, comment, text, number, word, operator] = match;
  if (comment) {
    return "co";
  }
  if (text) {
    return "st";
  }
  if (number) {
    return "dv";
  }
  if (operator) {
    return "op";
  }
  return word && LEAN_KEYWORDS.has(word) ? "kw" : null;
}

/** The Lean source `source` as text nodes and token spans, built without parsing any HTML. */
function leanTokens(source: string): Node[] {
  const nodes: Node[] = [];
  let last = 0;
  for (const match of source.matchAll(LEAN_TOKEN)) {
    nodes.push(document.createTextNode(source.slice(last, match.index)));
    const name = leanClass(match);
    if (name) {
      const span = document.createElement("span");
      span.className = name;
      span.textContent = match[0];
      nodes.push(span);
    } else {
      nodes.push(document.createTextNode(match[0]));
    }
    last = match.index + match[0].length;
  }
  nodes.push(document.createTextNode(source.slice(last)));
  return nodes;
}

function colourLean(): void {
  for (const code of document.querySelectorAll(".docs-article pre.lean > code, .docs-article pre > code.lean")) {
    code.replaceChildren(...leanTokens(code.textContent ?? ""));
  }
}

// ---- Code blocks: a Copy button on each --------------------------------------------------------
// The button goes on the box around the <pre> (Quarto's div.sourceCode, or a .code-box made here),
// not in the <pre>, so it floats over the corner and does not scroll with the code.

function boxOf(pre: HTMLElement): HTMLElement {
  const parent = pre.parentElement;
  if (parent?.classList.contains("sourceCode")) {
    return parent;
  }
  const box = document.createElement("div");
  box.className = "code-box";
  pre.before(box);
  box.append(pre);
  return box;
}

async function copied(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (cause) {
    // No clipboard here (a page not served over HTTPS or localhost), or the browser said no.
    console.warn("The code could not be copied.", cause);
    return false;
  }
}

function addCopyButton(pre: HTMLElement): void {
  const box = boxOf(pre);
  const button = document.createElement("button");
  button.type = "button";
  button.className = "copy-button";
  button.textContent = "Copy";
  button.setAttribute("aria-label", "Copy this code");
  button.addEventListener("click", async () => {
    button.textContent = (await copied(pre.innerText)) ? "Copied" : "Failed";
    window.setTimeout(() => {
      button.textContent = "Copy";
    }, COPIED_MS);
  });
  box.append(button);
  pre.addEventListener("scroll", () => box.classList.toggle("is-scrolled", pre.scrollLeft > 0), {
    passive: true,
  });
  // On a touch screen a tap on the code puts the button away and the next brings it back, for a
  // first line that ends under it and is too short to scroll.
  pre.addEventListener("click", () => box.classList.toggle("is-tucked"));
}

function addCopyButtons(): void {
  for (const pre of document.querySelectorAll<HTMLElement>(".docs-article pre")) {
    if (!pre.closest(".modal-content, .dep-modal-content")) {
      addCopyButton(pre);
    }
  }
}

foldContents();
markReading();
keepPlace();
colourLean();
addCopyButtons();
