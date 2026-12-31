// Windows custom title bar only. Captures the Media Session handlers the
// page itself registers (YouTube Music and friends), mirrors the resulting
// metadata/playback state to the native taskbar surfaces, and replays
// transport presses (thumbnail toolbar, system media overlay) back into
// those same handlers. The page's own registrations keep working untouched:
// the wrapper only records them before delegating.
(function () {
  if (window.top && window.top !== window) return;
  const mediaSession = navigator.mediaSession;
  if (!mediaSession || typeof mediaSession.setActionHandler !== "function") return;

  const handlers = new Map();
  const originalSetActionHandler = mediaSession.setActionHandler.bind(mediaSession);

  try {
    mediaSession.setActionHandler = (action, handler) => {
      if (handler == null) {
        handlers.delete(action);
      } else {
        handlers.set(action, handler);
      }
      scheduleSend();
      return originalSetActionHandler(action, handler);
    };
  } catch (_) {
    // A page that froze its mediaSession keeps its own handlers; the poll
    // below still mirrors metadata, and transport falls back to elements.
  }

  function handle(action) {
    const name = action === "toggle" ? toggleAction() : action;
    const handler = handlers.get(name);
    if (handler) {
      try {
        handler({ action: name });
        scheduleSend();
        return true;
      } catch (_) {
        return false;
      }
    }
    // No registered handler: the one transport every media element shares.
    if (name === "play" || name === "pause") {
      const media = document.querySelector("video, audio");
      if (!media) return false;
      const shouldPlay = name === "play" || media.paused;
      const run = shouldPlay ? media.play?.() : media.pause?.();
      run?.catch?.(() => {});
      scheduleSend();
      return true;
    }
    return false;
  }

  function toggleAction() {
    if (mediaSession.playbackState === "playing") return "pause";
    if (handlers.has("play")) return "play";
    if (handlers.has("pause")) return "pause";
    const media = document.querySelector("video, audio");
    return media && !media.paused ? "pause" : "play";
  }

  Object.defineProperty(window, "__PAKE_MEDIA__", {
    value: Object.freeze({ handle }),
    configurable: true,
  });

  let lastSent = "";
  let warned = false;
  let sendTimer = 0;

  function snapshot() {
    const metadata = mediaSession.metadata;
    return {
      title: String(metadata?.title || document.title || "").slice(0, 200),
      artist: String(metadata?.artist || "").slice(0, 200),
      album: String(metadata?.album || "").slice(0, 200),
      playbackState: String(mediaSession.playbackState || "none"),
      hasPrevious: handlers.has("previoustrack"),
      hasNext: handlers.has("nexttrack"),
    };
  }

  function send() {
    sendTimer = 0;
    const state = snapshot();
    const key = JSON.stringify(state);
    if (key === lastSent) return;
    lastSent = key;
    const invoke = window.__PAKE_NATIVE__?.core?.invoke;
    if (!invoke) return;
    invoke("set_media_state", state).catch((error) => {
      if (warned) return;
      warned = true;
      console.warn("[Pake] Failed to mirror media state:", error);
    });
  }

  function scheduleSend() {
    if (!sendTimer) sendTimer = setTimeout(send, 50);
  }

  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) scheduleSend();
  });
  // Handlers and metadata usually arrive after load (player widgets mount
  // late), and playback flips without any DOM mutation we can see.
  let polls = 0;
  setInterval(() => {
    if (document.hidden) return;
    polls += 1;
    // Heartbeat: the native side re-applies thumbnail buttons on every
    // report, and Explorer does not always keep them. Force a resend every
    // ~5s even when the snapshot is unchanged.
    if (polls % 5 === 0) lastSent = "";
    scheduleSend();
  }, 1000);
  scheduleSend();
})();
