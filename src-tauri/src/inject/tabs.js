// Tab strip for GitHub pages (Windows custom title bar): one tab per
// repository/page, each backed by its own child webview in the same window
// (see app/tabs.rs). This script runs in the MAIN webview, which hosts the
// strip itself; the strip stays visible above child tabs because they are
// laid out below it. DOM APIs only — GitHub enforces Trusted Types on some
// pages, so no innerHTML assignment anywhere here.
(function () {
  if (window.top && window.top !== window) return;
  if (!/(^|\.)github\.com$/.test(window.location?.hostname || "")) return;

  const STRIP_HEIGHT = 36;
  let bar = null;
  let tabsWrap = null;
  let topOffset = 62;

  function invoke(command, args) {
    return (
      window.__PAKE_NATIVE__?.core?.invoke?.(command, args) ??
      Promise.reject(new Error("no bridge"))
    );
  }

  // The strip sits right below the site header's current bottom edge:
  // at scroll 0 the header is pushed down by our own 36px padding, and
  // once stuck it returns to the viewport top — rect.bottom tracks both.
  function headerBottom() {
    const candidates = document.querySelectorAll(
      ".Header, header.Header, [role='banner'], header",
    );
    for (const el of candidates) {
      const rect = el.getBoundingClientRect();
      if (rect.top < 40 && rect.height >= 40 && rect.height <= 96) return rect.bottom;
    }
    return 62;
  }

  function ensureStyle() {
    if (document.getElementById("pake-tabs-style")) return;
    const style = document.createElement("style");
    style.id = "pake-tabs-style";
    style.textContent =
      "html.pake-tabs-on { padding-top: " + STRIP_HEIGHT + "px !important; }";
    (document.head || document.documentElement).appendChild(style);
  }

  function makeTabButton(tab, index, active) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "pake-tab";
    button.style.cssText =
      "display:inline-flex;align-items:center;gap:6px;height:28px;max-width:220px;" +
      "padding:0 10px;border:0;border-radius:6px 6px 0 0;cursor:pointer;font:inherit;font-size:12px;" +
      (active
        ? "background:#1f6feb;color:#ffffff;"
        : "background:transparent;color:#c9d1d9;");
    const label = document.createElement("span");
    label.textContent = tab.title || tab.url;
    label.style.cssText = "overflow:hidden;text-overflow:ellipsis;white-space:nowrap;";
    button.appendChild(label);
    button.addEventListener("click", () => {
      invoke("activate_tab", { index }).then(refresh).catch(() => {});
    });
    if (index > 0) {
      const close = document.createElement("span");
      close.textContent = "×";
      close.title = "Close tab";
      close.style.cssText = "opacity:.75;padding:0 2px;";
      close.addEventListener("click", (event) => {
        event.stopPropagation();
        invoke("close_tab", { index }).then(refresh).catch(() => {});
      });
      button.appendChild(close);
    }
    return button;
  }

  function ensureBar() {
    if (bar && document.body && document.body.contains(bar)) return bar;
    if (!document.body) return null;
    ensureStyle();
    document.documentElement.classList.add("pake-tabs-on");

    bar = document.createElement("div");
    bar.id = "pake-tabs-bar";
    bar.setAttribute("dir", "ltr");
    bar.style.cssText =
      "position:fixed;left:0;right:0;height:" + STRIP_HEIGHT + "px;" +
      "display:flex;align-items:flex-end;gap:4px;padding:4px 8px 0;" +
      "z-index:2147483646;background:#010409;color:#f0f6fc;" +
      "font-family:system-ui,sans-serif;font-size:12px;user-select:none;";

    tabsWrap = document.createElement("div");
    tabsWrap.style.cssText =
      "display:flex;align-items:flex-end;gap:4px;overflow-x:auto;flex:1;min-width:0;height:100%;";
    bar.appendChild(tabsWrap);

    const add = document.createElement("button");
    add.type = "button";
    add.textContent = "+";
    add.title = "New tab";
    add.style.cssText =
      "flex:none;width:28px;height:28px;border:0;border-radius:6px;background:transparent;" +
      "color:#c9d1d9;font:inherit;font-size:16px;line-height:1;cursor:pointer;";
    add.addEventListener("click", () => {
      invoke("open_tab", {}).then(refresh).catch(() => {});
    });
    bar.appendChild(add);

    document.body.appendChild(bar);
    syncOffset();
    return bar;
  }

  function render(snapshot) {
    if (!ensureBar() || !tabsWrap) return;
    tabsWrap.replaceChildren();
    (snapshot?.tabs || []).forEach((tab, index) => {
      tabsWrap.appendChild(makeTabButton(tab, index, index === snapshot.active));
    });
  }

  async function refresh() {
    try {
      render(await invoke("get_tabs"));
    } catch (_) {}
  }

  function syncOffset() {
    if (!bar) return;
    const bottom = headerBottom();
    bar.style.top = bottom + "px";
    if (Math.abs(bottom - topOffset) > 0.5) {
      topOffset = bottom;
      invoke("tabs_set_offset", { top: bottom }).catch(() => {});
    }
  }

  function start() {
    if (!ensureBar()) {
      const waitBody = new MutationObserver(() => {
        if (ensureBar()) {
          waitBody.disconnect();
          refresh();
        }
      });
      waitBody.observe(document.documentElement, { childList: true });
      return;
    }
    refresh();
    window.addEventListener("resize", syncOffset);
    setInterval(() => {
      if (document.hidden) return;
      ensureBar();
      syncOffset();
      refresh();
    }, 1500);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start, { once: true });
  } else {
    start();
  }
})();
