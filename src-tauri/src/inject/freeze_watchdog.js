// Page freeze / memory watchdog. When a page spins in an infinite loop, or
// allocates until the renderer runs out of memory, the web process is usually
// left alive but unresponsive. This script detects that from inside the page
// and reloads it, with the same 2-reloads-in-60-seconds limit the native
// renderer-crash path uses, so a page that hangs on every load is not
// reloaded forever.
(function () {
  if (window.top && window.top !== window) return;
  const config = window["pakeConfig"] || {};
  if (config.freeze_watchdog !== true) return;

  const RELOAD_LIMIT = 2;
  const RELOAD_WINDOW_MS = 60_000;
  const STALL_CHECK_MS = 5_000;
  const MEMORY_LIMIT_BYTES = 1.5 * 1024 * 1024 * 1024; // 1.5 GiB
  const TICK_TIMEOUT_MS = 2_000;

  let lastTick = Date.now();
  let reloads = [];

  function now() {
    return Date.now();
  }

  function canReload() {
    const cutoff = now() - RELOAD_WINDOW_MS;
    reloads = reloads.filter((at) => at > cutoff);
    if (reloads.length >= RELOAD_LIMIT) return false;
    reloads.push(now());
    return true;
  }

  function reload() {
    if (!canReload()) return;
    try {
      location.reload();
    } catch (_) {}
  }

  function memoryExhausted() {
    const memory = performance?.memory;
    if (!memory) return false;
    const used = memory.usedJSHeapSize;
    const limit = memory.jsHeapSizeLimit || MEMORY_LIMIT_BYTES;
    return used > Math.min(limit * 0.92, MEMORY_LIMIT_BYTES);
  }

  // A main thread that stopped advancing its timer is frozen; reload it.
  // The check runs from a worker thread so a blocked main thread cannot
  // also stop the check.
  let worker = null;
  try {
    const blob = new Blob(
      [
        "let last = Date.now(); \
         onmessage = (event) => { last = Date.now(); }; \
         setInterval(() => { if (Date.now() - last > " +
          TICK_TIMEOUT_MS +
          ") postMessage('frozen'); }, " +
          STALL_CHECK_MS +
          ");",
      ],
      { type: "application/javascript" },
    );
    worker = new Worker(URL.createObjectURL(blob));
    worker.onmessage = (event) => {
      if (event.data === "frozen") reload();
    };
  } catch (_) {
    worker = null;
  }

  function heartbeat() {
    lastTick = now();
    if (worker) {
      try {
        worker.postMessage("tick");
      } catch (_) {}
    }
    if (memoryExhausted()) reload();
  }
  setInterval(heartbeat, 1_000);
  heartbeat();

  // Also watch the page visibility: a tab that was frozen in the background
  // and comes back still frozen is not covered by the worker above.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) return;
    const elapsed = now() - lastTick;
    if (elapsed > TICK_TIMEOUT_MS) reload();
    lastTick = now();
    if (memoryExhausted()) reload();
  });
})();
