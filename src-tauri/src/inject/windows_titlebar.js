// Windows custom title bar (frameless windows): injected chrome in the
// OpenIDEA shape — Back/Forward on the left, a drag region across the middle,
// and caption buttons flush with the right/top edges. The window itself is
// built without decorations, so this bar is the only title bar there is.
//
// The bar is painted with the page's own top-edge color (the sampling the
// macOS transparent title bar uses), and a fixed height is reserved so site
// headers are not hidden under it: normal flow content moves down by the
// html padding, and fixed/sticky site headers near the top are shifted down
// by the same amount (and restored in fullscreen, where the bar hides).
(function () {
  const BAR_HEIGHT = 40;

  // Foreground that stays legible on a sampled page color.
  function foregroundForColor(color) {
    const luminance = 0.2126 * color.red + 0.7152 * color.green + 0.0722 * color.blue;
    return luminance > 150 ? "#1b1b1f" : "#f5f5f7";
  }

  // A site header worth shifting out from under the bar: pinned to the top
  // of the viewport and header-sized, not a full-height sidebar or modal.
  function isFixedHeaderCandidate({ position, top, height, viewportHeight }) {
    if (position !== "fixed" && position !== "sticky") return false;
    if (!(top >= 0 && top < BAR_HEIGHT)) return false;
    if (!(height > 0)) return false;
    return height <= Math.min(180, viewportHeight * 0.35);
  }

  // Exposed for unit tests; the functional path below is the only consumer.
  Object.defineProperty(window, "__PAKE_WINDOWS_TITLEBAR__", {
    value: Object.freeze({ BAR_HEIGHT, foregroundForColor, isFixedHeaderCandidate }),
    configurable: true,
  });

  const config = window["pakeConfig"] || {};
  const platform =
    navigator.userAgentData?.platform || navigator.platform || navigator.userAgent || "";
  // The Rust side marks main-window pages explicitly; the Windows fallback
  // covers any build path where that flag did not arrive, while page-opened
  // popups (marked page_popup) keep their native decorations and no bar.
  const isWindows = /win/i.test(platform);
  const marked = config.windows_custom_title_bar === true;
  const unmarkedMainWindow = isWindows && config.page_popup !== true;
  if (!isWindows || (!marked && !unmarkedMainWindow)) return;
  if (window.top && window.top !== window) return;

  // Merge mode (YouTube Music, GitHub): instead of reserving a strip above
  // the page, our bar goes transparent and takes the site header's own
  // height so the logo, search box and avatar sit inside the same band as
  // our nav/caption buttons. The header gets physical side insets for the
  // button groups; no html padding and no fixed-header shifting apply.
  const merged =
    /(^|\.)music\.youtube\.com$/.test(location.hostname) ||
    location.hostname === "github.com";
  const mergedOriginals = new Map();

  // Glyph shapes built with DOM APIs, never innerHTML: pages with a
  // Trusted Types policy (YouTube Music) block string HTML assignment and
  // the whole bar build would die on the first button.
  const SVG_NS = "http://www.w3.org/2000/svg";
  const ICON_SHAPES = {
    back: [
      [
        "path",
        {
          d: "M10.5 3L4.5 8L10.5 13",
          "stroke-width": "1.4",
          "stroke-linecap": "round",
          "stroke-linejoin": "round",
        },
      ],
    ],
    forward: [
      [
        "path",
        {
          d: "M5.5 3L11.5 8L5.5 13",
          "stroke-width": "1.4",
          "stroke-linecap": "round",
          "stroke-linejoin": "round",
        },
      ],
    ],
    minimize: [["path", { d: "M3 8.5H13" }]],
    maximize: [["rect", { x: "3.5", y: "3.5", width: "9", height: "9", rx: "1" }]],
    restore: [
      ["rect", { x: "3.5", y: "5.5", width: "7", height: "7", rx: "1" }],
      ["path", { d: "M5.5 3.5H11.5C12.0523 3.5 12.5 3.94772 12.5 4.5V10.5" }],
    ],
    close: [["path", { d: "M3.5 3.5L12.5 12.5M12.5 3.5L3.5 12.5" }]],
  };

  function makeSvg(name) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("width", "16");
    svg.setAttribute("height", "16");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("aria-hidden", "true");
    for (const [tag, attrs] of ICON_SHAPES[name] || []) {
      const el = document.createElementNS(SVG_NS, tag);
      for (const [key, value] of Object.entries(attrs)) {
        el.setAttribute(key, value);
      }
      el.setAttribute("stroke", "currentColor");
      svg.appendChild(el);
    }
    return svg;
  }

  const CSS = `
    html.pake-wtb-on {
      padding-top: ${BAR_HEIGHT}px !important;
      scroll-padding-top: ${BAR_HEIGHT}px !important;
    }
    #pake-top-dom { display: none !important; }
    #pake-windows-title-bar {
      position: fixed; top: 0; left: 0; right: 0; height: ${BAR_HEIGHT}px;
      display: flex; align-items: stretch; z-index: 2147483647;
      color: #1b1b1f; background: transparent;
      font-family: system-ui, "Segoe UI", sans-serif; font-size: 12px;
      user-select: none; -webkit-user-select: none;
      box-shadow: inset 0 -1px 0 rgba(127, 127, 140, 0.25);
    }
    #pake-windows-title-bar .pake-wtb-group { display: flex; align-items: stretch; flex: none; }
    #pake-windows-title-bar button {
      appearance: none; -webkit-appearance: none; border: 0; background: transparent;
      color: inherit; margin: 0; padding: 0; cursor: default;
      display: inline-flex; align-items: center; justify-content: center;
    }
    #pake-windows-title-bar .pake-wtb-nav { width: 36px; }
    #pake-windows-title-bar .pake-wtb-caption { width: 46px; }
    #pake-windows-title-bar .pake-wtb-caption:hover,
    #pake-windows-title-bar .pake-wtb-nav:not(:disabled):hover { background: rgba(127, 127, 140, 0.22); }
    #pake-windows-title-bar .pake-wtb-close:hover { background: #e81123; color: #ffffff; }
    #pake-windows-title-bar button:disabled { opacity: 0.35; }
    /* Halo guarantees glyphs read on either polarity of page background. */
    #pake-windows-title-bar button svg {
      filter: drop-shadow(0 0 1px rgba(0, 0, 0, 0.6)) drop-shadow(0 0 1px rgba(255, 255, 255, 0.45));
    }
    #pake-windows-title-bar .pake-wtb-drag {
      flex: 1; min-width: 24px; display: flex; align-items: center; justify-content: center;
      overflow: hidden; cursor: default;
    }
    #pake-windows-title-bar .pake-wtb-title {
      pointer-events: none; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
      max-width: 60%; opacity: 0.85;
    }
  `;

  let bar = null;
  let dragRegion = null;
  let titleEl = null;
  let backButton = null;
  let forwardButton = null;
  let maximizeButton = null;
  let shown = false;
  // Site headers we shifted: element -> its original inline `top`.
  const shifted = new Map();

  function appWindow() {
    return window.__PAKE_NATIVE__?.window?.getCurrentWindow?.();
  }

  function invoke(command, args) {
    return window.__PAKE_NATIVE__?.core?.invoke?.(command, args) ?? Promise.reject(new Error("no bridge"));
  }

  function makeButton(className, label, icon, onClick) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = className;
    button.setAttribute("aria-label", label);
    button.title = label;
    button.appendChild(makeSvg(icon));
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      onClick();
    });
    return button;
  }

  function buildBar() {
    if (bar || !document.body) return;
    // Route through styles.js so stylesheet order survives strict CSP.
    // Also append a real style element: if the adopted-sheet path silently
    // drops this sheet on some engine, the bar must still be laid out.
    if (typeof window.__PAKE_INJECT_STYLE__ === "function") {
      window.__PAKE_INJECT_STYLE__(CSS, "pake-windows-titlebar-style");
    }
    if (!document.getElementById("pake-windows-titlebar-style")) {
      const style = document.createElement("style");
      style.id = "pake-windows-titlebar-style";
      style.textContent = CSS;
      document.head.appendChild(style);
    }

    bar = document.createElement("div");
    bar.id = "pake-windows-title-bar";
    // Caption order is a Windows convention (nav left, captions flush right
    // with close last) regardless of the page's own direction: an RTL page
    // (Arabic YouTube Music) would otherwise mirror the whole flex row.
    bar.setAttribute("dir", "ltr");
    // Critical layout inline, plus an immediate theme-aware fallback paint:
    // until the page color is sampled the bar must not be transparent with
    // dark glyphs on a dark page (invisible).
    bar.style.cssText =
      "position:fixed;top:0;left:0;right:0;height:" +
      BAR_HEIGHT +
      "px;display:flex;align-items:stretch;z-index:2147483647;";
    const prefersDark = window.matchMedia?.("(prefers-color-scheme: dark)")?.matches;
    bar.style.backgroundColor = prefersDark ? "rgb(32, 32, 32)" : "rgb(243, 243, 243)";
    bar.style.color = prefersDark ? "#f5f5f7" : "#1b1b1f";

    const left = document.createElement("div");
    left.className = "pake-wtb-group";
    backButton = makeButton("pake-wtb-nav", "Back", "back", () =>
      invoke("webview_navigate", { action: "back" }).catch(() => {}),
    );
    forwardButton = makeButton("pake-wtb-nav", "Forward", "forward", () =>
      invoke("webview_navigate", { action: "forward" }).catch(() => {}),
    );
    backButton.disabled = true;
    forwardButton.disabled = true;
    left.append(backButton, forwardButton);

    dragRegion = document.createElement("div");
    dragRegion.className = "pake-wtb-drag";
    dragRegion.setAttribute("data-tauri-drag-region", "");
    titleEl = document.createElement("span");
    titleEl.className = "pake-wtb-title";
    dragRegion.appendChild(titleEl);
    dragRegion.addEventListener("mousedown", (event) => {
      if (event.button !== 0) return;
      if (event.detail === 2) {
        appWindow()?.toggleMaximize?.()?.catch?.(() => {});
      } else if (event.buttons === 1) {
        appWindow()?.startDragging?.()?.catch?.(() => {});
      }
    });

    const right = document.createElement("div");
    right.className = "pake-wtb-group";
    const minimizeButton = makeButton("pake-wtb-caption", "Minimize", "minimize", () =>
      appWindow()?.minimize?.(),
    );
    maximizeButton = makeButton("pake-wtb-caption", "Maximize", "maximize", async () => {
      const win = appWindow();
      if (!win) return;
      if (await win.isFullscreen?.().catch(() => false)) {
        win.setFullscreen?.(false);
      } else {
        win.toggleMaximize?.()?.catch?.(() => {});
      }
    });
    const closeButton = makeButton("pake-wtb-caption pake-wtb-close", "Close", "close", () =>
      appWindow()?.close?.(),
    );
    right.append(minimizeButton, maximizeButton, closeButton);

    bar.append(left, dragRegion, right);
    document.body.appendChild(bar);

    if (merged) {
      bar.style.height = "64px";
      bar.style.backgroundColor = "transparent";
      bar.style.boxShadow = "none";
      bar.style.pointerEvents = "none";
      dragRegion.style.pointerEvents = "auto";
      dragRegion.style.height = "8px";
      dragRegion.style.alignSelf = "flex-start";
      for (const group of bar.querySelectorAll(".pake-wtb-group")) {
        group.style.pointerEvents = "auto";
      }
    }
  }

  function restoreShifted() {
    for (const [element, original] of shifted) {
      if (original.value) {
        element.style.setProperty("top", original.value, original.priority);
      } else {
        element.style.removeProperty("top");
      }
    }
    shifted.clear();
  }

  function setShown(next) {
    if (!bar || next === shown) return;
    shown = next;
    bar.style.display = next ? "flex" : "none";
    document.documentElement.classList.toggle("pake-wtb-on", next && !merged);
    if (next) {
      adjustSiteHeaders();
      applyMergedInsets();
    } else {
      restoreShifted();
      restoreMergedInsets();
    }
  }

  function siteHeaderElement() {
    // Most reliable anchor: the search input lives inside the header band,
    // so walk up from it to the widest ancestor still pinned to the top.
    let el =
      document.querySelector(
        "input#search, input[name='search_query'], #search-input input, input#query-builder-test, .Header-search input, header input",
      ) || null;
    while (el && el !== document.body) {
      const rect = el.getBoundingClientRect();
      if (rect.top < 10 && rect.height >= 40 && rect.height <= 96) return el;
      el = el.parentElement;
    }
    const candidates = document.querySelectorAll(
      "ytmusic-header, ytmusic-nav-bar, #header, ytd-masthead, #masthead-container, header.Header, .Header, [role='banner'], header",
    );
    for (const candidate of candidates) {
      const rect = candidate.getBoundingClientRect();
      if (rect.height >= 40 && rect.height <= 96 && rect.top < 10) return candidate;
    }
    return null;
  }

  // The merged bar is transparent, so glyph color must come from the site
  // header's own painted background, not the OS theme: dark glyphs on a
  // dark header (or vice versa) are invisible.
  function applyMergedForeground(header) {
    let el = header;
    while (el && el !== document.body) {
      const color = toRgb(window.getComputedStyle(el).backgroundColor);
      if (color) {
        bar.style.color = foregroundForColor(color);
        return;
      }
      el = el.parentElement;
    }
    syncMergedForeground();
  }

  // Fallback when no opaque ancestor exists (transparent header chain):
  // sample the painted page just under the bar, like the normal paint does.
  function syncMergedForeground() {
    if (!merged || !shown || !bar) return;
    const color = pageTopColor();
    if (color) {
      bar.style.color = foregroundForColor(color);
    }
  }

  // Reserve physical room for our button groups inside the site header:
  // nav buttons on the left, caption buttons on the right (the bar itself
  // is dir=ltr even on RTL pages, so physical sides are the right ones).
  function applyMergedInsets() {
    if (!merged || !shown || !bar) return;
    const header = siteHeaderElement();
    if (!header) return;
    const rect = header.getBoundingClientRect();
    if (rect.height >= 48 && rect.height <= 96) {
      bar.style.height = `${rect.height}px`;
    }
    if (!mergedOriginals.has(header)) {
      const computed = window.getComputedStyle(header);
      mergedOriginals.set(header, {
        paddingLeft: header.style.paddingLeft,
        paddingRight: header.style.paddingRight,
        computedLeft: Number.parseFloat(computed.paddingLeft) || 0,
        computedRight: Number.parseFloat(computed.paddingRight) || 0,
      });
    }
    const original = mergedOriginals.get(header);
    header.style.paddingLeft = `${Math.max(original.computedLeft, 84)}px`;
    header.style.paddingRight = `${Math.max(original.computedRight, 150)}px`;
    applyMergedForeground(header);
  }

  function restoreMergedInsets() {
    for (const [header, original] of mergedOriginals) {
      if (original.paddingLeft) {
        header.style.setProperty("padding-left", original.paddingLeft);
      } else {
        header.style.removeProperty("padding-left");
      }
      if (original.paddingRight) {
        header.style.setProperty("padding-right", original.paddingRight);
      } else {
        header.style.removeProperty("padding-right");
      }
    }
    mergedOriginals.clear();
  }

  // Shift fixed/sticky site headers that sit under the bar down by its
  // height. `html` padding cannot move fixed elements, and sticky ones keep
  // their own threshold; both need their `top` adjusted. Original inline
  // values are restored when the bar hides (fullscreen).
  function adjustSiteHeaders() {
    if (!shown || !document.body || merged) return;
    for (const element of shifted.keys()) {
      if (!element.isConnected) shifted.delete(element);
    }
    const viewportHeight = window.innerHeight || 0;
    for (const element of document.body.getElementsByTagName("*")) {
      if (bar.contains(element) || shifted.has(element)) continue;
      const computed = window.getComputedStyle(element);
      const position = computed.position;
      if (position !== "fixed" && position !== "sticky") continue;
      const rect = element.getBoundingClientRect();
      const top = position === "sticky" ? Number.parseFloat(computed.top) : rect.top;
      if (!isFixedHeaderCandidate({ position, top, height: rect.height, viewportHeight })) {
        continue;
      }
      shifted.set(element, {
        value: element.style.top,
        priority: element.style.getPropertyPriority("top"),
      });
      const shiftedTop = position === "sticky" ? BAR_HEIGHT : rect.top + BAR_HEIGHT;
      element.style.setProperty("top", `${shiftedTop}px`, element.style.getPropertyPriority("top"));
    }
  }

  // --- Adaptive color: same sampling as the macOS transparent title bar ---
  const SAMPLE_POINTS = [0.25, 0.5, 0.75];
  const MIN_ALPHA = 128;
  let probe = null;
  let lastColorKey = "";

  function toRgb(value) {
    if (!value || value === "transparent") return null;
    if (!probe) {
      const canvas = document.createElement("canvas");
      canvas.width = 1;
      canvas.height = 1;
      probe = canvas.getContext("2d", { willReadFrequently: true });
      if (!probe) return null;
    }
    probe.clearRect(0, 0, 1, 1);
    probe.fillStyle = "rgba(0, 0, 0, 0)";
    probe.fillStyle = value;
    probe.fillRect(0, 0, 1, 1);
    const [red, green, blue, alpha] = probe.getImageData(0, 0, 1, 1).data;
    return alpha >= MIN_ALPHA ? { red, green, blue } : null;
  }

  function backgroundAt(x) {
    // Sample just below the bar: at y=0 the bar itself would win the hit test.
    let element = document.elementFromPoint(x, BAR_HEIGHT + 1);
    while (element && element !== bar) {
      const color = toRgb(window.getComputedStyle(element).backgroundColor);
      if (color) return color;
      element = element.parentElement;
    }
    return null;
  }

  function pageTopColor() {
    const width = window.innerWidth;
    if (!width) return null;
    const samples = SAMPLE_POINTS.map((share) => backgroundAt(Math.floor(width * share)));
    const keys = samples.map((color) => (color ? `${color.red},${color.green},${color.blue}` : ""));
    const majority = keys.findIndex((key, index) => key && keys.indexOf(key, index + 1) !== -1);
    return samples[majority === -1 ? 1 : majority];
  }

  function themeColor() {
    const tags = document.querySelectorAll?.('meta[name="theme-color"]') || [];
    for (const tag of tags) {
      const media = tag.getAttribute("media");
      if (media && !window.matchMedia?.(media)?.matches) continue;
      const color = toRgb(tag.getAttribute("content"));
      if (color) return color;
    }
    return null;
  }

  function paintBar() {
    if (!bar || !shown || merged) return;
    const color = pageTopColor() || themeColor();
    if (!color) return;
    const key = `${color.red},${color.green},${color.blue}`;
    if (key === lastColorKey) return;
    lastColorKey = key;
    bar.style.backgroundColor = `rgb(${color.red}, ${color.green}, ${color.blue})`;
    bar.style.color = foregroundForColor(color);
  }

  // --- Window/navigation state sync ---
  async function syncWindowState() {
    const win = appWindow();
    if (!win) return;
    const [fullscreen, maximized] = await Promise.all([
      win.isFullscreen?.().catch(() => false) ?? false,
      win.isMaximized?.().catch(() => false) ?? false,
    ]);
    setShown(!fullscreen);
    if (maximizeButton) {
      const restore = Boolean(fullscreen || maximized);
      maximizeButton.replaceChildren(makeSvg(restore ? "restore" : "maximize"));
      maximizeButton.title = restore ? "Restore" : "Maximize";
      maximizeButton.setAttribute("aria-label", maximizeButton.title);
    }
    // In merged mode the centered app name would sit over the site's own
    // header content; the site header already says where you are.
    if (titleEl && !merged) titleEl.textContent = document.title || "";
    if (shown) {
      paintBar();
      adjustSiteHeaders();
      applyMergedInsets();
      syncMergedForeground();
    }
  }

  async function syncNavigationState() {
    if (!backButton || !shown) return;
    try {
      const state = await invoke("get_navigation_state");
      backButton.disabled = !state?.canGoBack;
      forwardButton.disabled = !state?.canGoForward;
    } catch (_) {
      backButton.disabled = true;
      forwardButton.disabled = true;
    }
  }

  let scheduled = 0;
  function schedule() {
    if (scheduled) return;
    scheduled = setTimeout(() => {
      scheduled = 0;
      syncWindowState();
      syncNavigationState();
    }, 120);
  }

  function start() {
    buildBar();
    if (!bar) {
      // Body not parsed yet: build as soon as it appears instead of giving
      // up (document-start injection can race the parser).
      const waitBody = new MutationObserver(() => {
        buildBar();
        if (bar) {
          waitBody.disconnect();
          finishStart();
        }
      });
      waitBody.observe(document.documentElement, { childList: true });
      return;
    }
    finishStart();
  }

  function finishStart() {
    shown = true;
    bar.style.display = "flex";
    if (!merged) {
      document.documentElement.classList.add("pake-wtb-on");
    }
    applyMergedInsets();
    syncWindowState();
    syncNavigationState();

    // The debounced sync re-applies the header shift; scanning every element
    // per mutation batch would be too costly on busy pages.
    const observer = new MutationObserver(schedule);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class", "style", "data-theme"],
    });
    if (document.body) {
      observer.observe(document.body, {
        attributes: true,
        attributeFilter: ["class", "style", "data-theme"],
      });
    }
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) schedule();
    });
    window.addEventListener("load", schedule);
    window.addEventListener("resize", schedule);
    window.addEventListener("popstate", schedule);
    window.addEventListener("hashchange", schedule);
    window
      .matchMedia?.("(prefers-color-scheme: dark)")
      ?.addEventListener?.("change", schedule);
    // SPAs repaint headers without touching html/body and replace header
    // elements wholesale; a slow poll catches what mutations miss. It rests
    // while hidden, like the color sampling.
    setInterval(() => {
      if (document.hidden) return;
      // Self-heal: if a page replaced document.body (document.write, SPA
      // shells) the bar went with it; rebuild instead of staying invisible.
      if (!bar || !document.body.contains(bar)) {
        bar = null;
        buildBar();
        if (bar) {
          bar.style.display = shown ? "flex" : "none";
          paintBar();
        }
      }
      syncWindowState();
      syncNavigationState();
    }, 1500);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start, { once: true });
  } else {
    start();
  }
})();
