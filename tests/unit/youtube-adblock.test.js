import fs from "node:fs";
import path from "node:path";
import { runInNewContext } from "node:vm";
import { describe, expect, it } from "vitest";

const source = fs.readFileSync(
  path.join(process.cwd(), "src-tauri/src/inject/youtube_adblock.js"),
  "utf-8",
);

function loadAdblock({ hostname = "music.youtube.com", adShowing = true, withVideo = true } = {}) {
  const removed = [];
  let intervalTick = null;
  let skipped = false;
  const video = withVideo
    ? { playbackRate: 1, muted: false, duration: 30, currentTime: 4 }
    : null;
  const adSlot = {
    remove() {
      removed.push(this);
    },
  };
  const classes = new Set(adShowing ? ["ad-showing"] : []);
  const window = { location: { hostname } };
  window.top = window;
  const context = {
    URL,
    window,
    document: {
      readyState: "complete",
      hidden: false,
      body: {},
      documentElement: { classList: { contains: (name) => classes.has(name) } },
      addEventListener() {},
      querySelector(selector) {
        if (selector === "video") return video;
        if (selector === "#movie_player") return null;
        if (selector === ".ad-showing") return adShowing ? {} : null;
        if (selector.includes("ytp-skip-ad")) {
          return {
            click() {
              skipped = true;
            },
          };
        }
        return null;
      },
      querySelectorAll() {
        return [adSlot];
      },
    },
    MutationObserver: class {
      observe() {}
    },
    setInterval: (callback) => {
      intervalTick = callback;
      return 1;
    },
    setTimeout: (callback) => {
      callback();
      return 0;
    },
    console,
  };
  context.window.location = context.window.location;
  runInNewContext(source, context);
  return {
    helpers: window.__PAKE_YT_ADBLOCK__,
    video,
    removed,
    tick: () => intervalTick?.(),
    wasSkipped: () => skipped,
  };
}

describe("YouTube adblock helpers", () => {
  it("matches YouTube hosts only", () => {
    const { helpers } = loadAdblock({ hostname: "example.com" });
    expect(helpers.isYouTubeHost("www.youtube.com")).toBe(true);
    expect(helpers.isYouTubeHost("music.youtube.com")).toBe(true);
    expect(helpers.isYouTubeHost("youtube.com")).toBe(true);
    expect(helpers.isYouTubeHost("notyoutube.com")).toBe(false);
    expect(helpers.isYouTubeHost("youtube.com.evil.com")).toBe(false);
    expect(helpers.AD_SELECTORS.length).toBeGreaterThan(5);
  });

  it("classifies ad URLs for network blocking and passes content", () => {
    const { helpers } = loadAdblock();
    expect(helpers.isAdUrl("https://googleads.g.doubleclick.net/pagead/id")).toBe(true);
    expect(helpers.isAdUrl("https://www.googleadservices.com/pagead/conversion/1")).toBe(true);
    expect(helpers.isAdUrl("https://www.youtube.com/api/stats/ads?x=1")).toBe(true);
    expect(helpers.isAdUrl("https://rr1.googlevideo.com/videoplayback?adformat=3")).toBe(true);
    expect(helpers.isAdUrl("https://rr1.googlevideo.com/videoplayback?itag=140")).toBe(false);
    expect(helpers.isAdUrl("https://music.youtube.com/youtubei/v1/player")).toBe(false);
    expect(helpers.isAdUrl("https://example.com/?adformat=1")).toBe(false);
    expect(helpers.isAdUrl("not a url")).toBe(false);
    // Broader networks beyond Google's.
    expect(helpers.isAdUrl("https://s.amazon-adsystem.com/iu3")).toBe(true);
    expect(helpers.isAdUrl("https://cdn.taboola.com/lib/trc/1.js")).toBe(true);
    expect(helpers.isAdUrl("https://ib.adnxs.com/ttj")).toBe(true);
    expect(helpers.isAdUrl("https://notcriteo.com/x")).toBe(false);
    expect(helpers.GENERIC_AD_SELECTORS.length).toBeGreaterThan(5);
  });

  it("fast-forwards and mutes the video while an ad plays", () => {
    const { video, tick, wasSkipped } = loadAdblock({ adShowing: true });
    tick();
    expect(video.playbackRate).toBe(16);
    expect(video.muted).toBe(true);
    expect(video.currentTime).toBeCloseTo(29.95);
    expect(wasSkipped).toBe(true);
  });

  it("leaves normal playback untouched", () => {
    const { video, tick, wasSkipped } = loadAdblock({ adShowing: false });
    tick();
    expect(video.playbackRate).toBe(1);
    expect(video.muted).toBe(false);
    expect(video.currentTime).toBe(4);
    expect(wasSkipped).toBe(false);
  });

  it("removes ad slots on tick", () => {
    const { removed, tick } = loadAdblock({ adShowing: false });
    // start() already ticked once at load.
    expect(removed.length).toBeGreaterThan(0);
    tick();
    expect(removed.length).toBeGreaterThan(1);
  });
});
