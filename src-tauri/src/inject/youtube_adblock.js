// Site-wide ad blocker with a YouTube special case: on every host it
// refuses fetch/XHR requests to ad networks and removes known ad iframes
// (AdSense units, Taboola/Outbrain widgets); on YouTube/YouTube Music it
// additionally removes ad slots and fast-forwards video ads (mute + 16x +
// skip button + seek to the end) while an ad plays. DOM APIs only —
// YouTube pages enforce Trusted Types, so string HTML assignment throws.
(function () {
  const FAST_RATE = 16;

  function isYouTubeHost(hostname) {
    return /(^|\.)youtube\.com$/.test(hostname || "");
  }

  // Ad containers and sponsored feed cards. `:has(...)` forms remove the
  // whole card so no empty slot is left in the feed.
  const AD_SELECTORS = [
    "ytd-ad-slot-renderer",
    "ytd-display-ad-renderer",
    "ytd-promoted-sparkles-web-renderer",
    "ytd-promoted-video-renderer",
    "ytmusic-ad-slot-renderer",
    "ytmusic-promoted-sparkles-renderer",
    "ytd-rich-item-renderer:has(ytd-ad-slot-renderer)",
    "ytmusic-rich-item-renderer:has(ytmusic-ad-slot-renderer)",
    "#player-ads",
    "#related .ad-slot-renderer",
  ];

  // Keep in sync with AD_HOST_SUFFIXES in app/window.rs (native layer).
  const AD_HOST_SUFFIXES = [
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "adservice.google.com",
    "ads.youtube.com",
    "amazon-adsystem.com",
    "adsrvr.org",
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "pubmatic.com",
    "rubiconproject.com",
    "openx.net",
    "appnexus.com",
    "adnxs.com",
    "casalemedia.com",
    "smartadserver.com",
    "media.net",
    "mgid.com",
    "quantserve.com",
    "adsafeprotected.com",
    "moatads.com",
    "lijit.com",
    "sovrn.com",
    "advertising.com",
    "scorecardresearch.com",
  ];

  // Known ad units on any site: AdSense `ins` tags and ad-network iframes.
  // Deliberately network-shaped selectors only — no generic class scraping
  // that could remove real content.
  const GENERIC_AD_SELECTORS = [
    "ins.adsbygoogle",
    "iframe[data-google-query-id]",
    'iframe[id^="google_ads_frame"]',
    'iframe[src*="doubleclick.net"]',
    'iframe[src*="googlesyndication.com"]',
    'iframe[src*="amazon-adsystem.com"]',
    'iframe[src*="taboola.com"]',
    'iframe[src*="outbrain.com"]',
    'iframe[src*="criteo.com"]',
  ];

  function isAdUrl(input) {
    try {
      const raw =
        typeof input === "string" ? input : input?.url || String(input || "");
      const url = new URL(raw, window.location.href);
      const host = url.hostname.toLowerCase();
      if (AD_HOST_SUFFIXES.some((s) => host === s || host.endsWith("." + s))) return true;
      if (host.endsWith("googlevideo.com")) {
        return (
          url.search.includes("adformat=") ||
          url.search.includes("&adcid=") ||
          url.pathname.includes("/ad/")
        );
      }
      if (host.endsWith("youtube.com")) {
        return url.pathname.startsWith("/api/stats/ads");
      }
      return false;
    } catch (_) {
      return false;
    }
  }

  function isAdShowing(doc) {
    const root = doc || document;
    if (root.documentElement?.classList?.contains("ad-showing")) return true;
    if (root.querySelector?.("#movie_player")?.classList?.contains("ad-showing")) return true;
    if (root.querySelector?.(".ad-showing")) return true;
    return false;
  }

  // Exposed for unit tests; the guards below are the only other consumer.
  Object.defineProperty(window, "__PAKE_YT_ADBLOCK__", {
    value: Object.freeze({
      FAST_RATE,
      AD_SELECTORS,
      GENERIC_AD_SELECTORS,
      isYouTubeHost,
      isAdShowing,
      isAdUrl,
    }),
    configurable: true,
  });

  if (window.top && window.top !== window) return;

  // Network layer inside the page: refuse ad-host requests before they are
  // sent. The native request handler blocks the same hosts at the engine
  // level; this covers fetch/XHR beacons the page issues itself.
  const originalFetch = window.fetch;
  if (typeof originalFetch === "function") {
    window.fetch = function (input, init) {
      if (isAdUrl(input)) {
        return Promise.reject(new TypeError("Blocked ad request"));
      }
      return originalFetch.call(window, input, init);
    };
  }
  if (typeof XMLHttpRequest === "function") {
    const originalOpen = XMLHttpRequest.prototype.open;
    const originalSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function (method, url, ...rest) {
      this.__pakeAdBlockUrl = url;
      return originalOpen.call(this, method, url, ...rest);
    };
    XMLHttpRequest.prototype.send = function (body) {
      if (isAdUrl(this.__pakeAdBlockUrl)) {
        try {
          this.abort();
        } catch (_) {}
        return;
      }
      return originalSend.call(this, body);
    };
  }

  function removeAds() {
    document.querySelectorAll(AD_SELECTORS.join(",")).forEach((el) => {
      try {
        el.remove();
      } catch (_) {}
    });
  }

  function removeGenericAds() {
    document.querySelectorAll(GENERIC_AD_SELECTORS.join(",")).forEach((el) => {
      try {
        el.remove();
      } catch (_) {}
    });
  }

  function fastForwardAd() {
    if (!isAdShowing()) return false;
    const video = document.querySelector("video");
    if (!video) return false;
    try {
      video.playbackRate = FAST_RATE;
    } catch (_) {}
    try {
      video.muted = true;
    } catch (_) {}
    document
      .querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button-modern")
      ?.click?.();
    const duration = video.duration;
    if (Number.isFinite(duration) && duration > 0 && duration <= 60) {
      try {
        video.currentTime = Math.max(0, duration - 0.05);
      } catch (_) {}
    }
    return true;
  }

  function tick() {
    removeAds();
    removeGenericAds();
    fastForwardAd();
  }

  let scheduled = 0;
  function schedule() {
    if (scheduled) return;
    scheduled = setTimeout(() => {
      scheduled = 0;
      tick();
    }, 120);
  }

  function start() {
    tick();
    if (document.body) {
      const observer = new MutationObserver(schedule);
      observer.observe(document.body, { childList: true, subtree: true });
    }
    // Ads start without DOM mutations we can rely on (streaming state
    // changes), so poll the player state while the page is visible.
    setInterval(() => {
      if (!document.hidden) tick();
    }, 600);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start, { once: true });
  } else {
    start();
  }
})();
