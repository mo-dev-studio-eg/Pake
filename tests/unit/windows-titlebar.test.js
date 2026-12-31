import fs from "node:fs";
import path from "node:path";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";

const titleBarSource = fs.readFileSync(
  path.join(process.cwd(), "src-tauri/src/inject/windows_titlebar.js"),
  "utf-8",
);
const mediaSource = fs.readFileSync(
  path.join(process.cwd(), "src-tauri/src/inject/media_session.js"),
  "utf-8",
);

function loadTitleBarHelpers() {
  const window = { pakeConfig: {} };
  const context = {
    window,
    navigator: { platform: "Win32", userAgent: "Mozilla/5.0 (Windows NT 10.0)" },
    document: {
      readyState: "loading",
      addEventListener() {},
    },
  };
  runInNewContext(titleBarSource, context);
  return window.__PAKE_WINDOWS_TITLEBAR__;
}

describe("Windows custom title bar helpers", () => {
  it("builds glyphs with DOM APIs, never innerHTML (Trusted Types pages block it)", () => {
    expect(titleBarSource.includes(".innerHTML")).toBe(false);
    expect(titleBarSource.includes("createElementNS")).toBe(true);
  });
  it("stays inert without the Windows custom-title-bar config", () => {
    const helpers = loadTitleBarHelpers();
    expect(helpers).toBeDefined();
    expect(helpers.BAR_HEIGHT).toBe(40);
  });

  it("picks a legible foreground for light and dark page colors", () => {
    const { foregroundForColor } = loadTitleBarHelpers();
    expect(foregroundForColor({ red: 250, green: 250, blue: 250 })).toBe("#1b1b1f");
    expect(foregroundForColor({ red: 12, green: 14, blue: 20 })).toBe("#f5f5f7");
    // Pure green is bright by luminance even though it reads saturated.
    expect(foregroundForColor({ red: 0, green: 255, blue: 0 })).toBe("#1b1b1f");
  });

  it("only shifts header-sized fixed/sticky elements pinned under the bar", () => {
    const { isFixedHeaderCandidate } = loadTitleBarHelpers();
    const base = { position: "fixed", top: 0, height: 64, viewportHeight: 900 };
    expect(isFixedHeaderCandidate(base)).toBe(true);
    expect(isFixedHeaderCandidate({ ...base, position: "sticky" })).toBe(true);
    expect(isFixedHeaderCandidate({ ...base, top: 40 })).toBe(false);
    expect(isFixedHeaderCandidate({ ...base, top: 12 })).toBe(true);
    expect(isFixedHeaderCandidate({ ...base, position: "absolute" })).toBe(false);
    expect(isFixedHeaderCandidate({ ...base, height: 0 })).toBe(false);
    expect(isFixedHeaderCandidate({ ...base, height: 400 })).toBe(false);
    expect(isFixedHeaderCandidate({ ...base, height: 200, viewportHeight: 500 })).toBe(false);
  });
});

function loadMediaSession({ playbackState = "paused" } = {}) {
  const registered = new Map();
  const mediaSession = {
    playbackState,
    metadata: { title: "Song", artist: "Band", album: "Record" },
    setActionHandler(action, handler) {
      if (handler == null) registered.delete(action);
      else registered.set(action, handler);
    },
  };
  const calls = [];
  const timers = [];
  const window = {
    __PAKE_NATIVE__: {
      core: {
        invoke(command, args) {
          calls.push({ command, args });
          return Promise.resolve();
        },
      },
    },
  };
  window.top = window;
  const context = {
    window,
    navigator: { mediaSession },
    document: {
      hidden: false,
      title: "Page Title",
      addEventListener() {},
      querySelector: () => null,
    },
    setTimeout: (callback) => {
      timers.push(callback);
      return timers.length;
    },
    setInterval: () => 0,
    console,
  };
  runInNewContext(mediaSource, context);
  return {
    window,
    mediaSession,
    registered,
    calls,
    flush() {
      for (const callback of timers.splice(0)) callback();
    },
  };
}

describe("Windows media session capture", () => {
  it("replays transport presses to the handlers the page registered", () => {
    const { window, mediaSession } = loadMediaSession();
    const played = [];
    mediaSession.setActionHandler("previoustrack", (details) => played.push(details));
    mediaSession.setActionHandler("play", (details) => played.push(details));

    expect(window.__PAKE_MEDIA__.handle("previoustrack")).toBe(true);
    expect(played).toEqual([{ action: "previoustrack" }]);

    // Paused with a play handler: the thumbnail toggle resolves to play.
    expect(window.__PAKE_MEDIA__.handle("toggle")).toBe(true);
    expect(played).toEqual([{ action: "previoustrack" }, { action: "play" }]);

    expect(window.__PAKE_MEDIA__.handle("nexttrack")).toBe(false);
  });

  it("mirrors metadata and handler presence to the native side", () => {
    const { mediaSession, calls, flush } = loadMediaSession();
    mediaSession.setActionHandler("nexttrack", () => {});
    flush();

    expect(calls).toEqual([
      {
        command: "set_media_state",
        args: {
          title: "Song",
          artist: "Band",
          album: "Record",
          playbackState: "paused",
          hasPrevious: false,
          hasNext: true,
        },
      },
    ]);
  });

  it("does not resend an unchanged state", () => {
    const { calls, flush } = loadMediaSession();
    flush();
    flush();
    expect(calls).toHaveLength(1);
  });
});
