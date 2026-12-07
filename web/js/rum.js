// @ts-check

/**
 * Send a same-origin Web RUM event to POST /api/rum (never throws, CSP-safe).
 * @param {"span" | "error"} kind
 * @param {string} name
 * @param {number} durMs
 * @param {boolean} ok
 * @param {string} [detail]
 */
export function sendRum(kind, name, durMs = 0, ok = true, detail = "") {
  try {
    const body = JSON.stringify({
      kind,
      name,
      dur_ms: Math.max(0, Math.round(durMs)),
      ok,
      detail: detail.slice(0, 300),
    });
    if (navigator.sendBeacon) {
      navigator.sendBeacon("/api/rum", new Blob([body], { type: "application/json" }));
    } else {
      void fetch("/api/rum", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body,
        keepalive: true,
      });
    }
  } catch {
    /* ignore telemetry errors */
  }
}

/**
 * Wire navigation timing + uncaught browser errors into POST /api/rum.
 */
export function initRum() {
  window.addEventListener("load", () => {
    setTimeout(() => {
      const nav = performance.getEntriesByType("navigation")[0];
      if (nav && "duration" in nav) {
        const t = /** @type {PerformanceNavigationTiming} */ (nav);
        const ttfb = Math.round(t.responseStart - t.requestStart);
        sendRum("span", "ui.pageload", t.loadEventEnd || t.duration, true, `ttfb=${ttfb}ms`);
      }
    }, 0);
  });

  window.addEventListener("error", (e) => {
    sendRum("error", "ui.error", 0, false, `${e.message} (${e.filename}:${e.lineno})`);
  });

  window.addEventListener("unhandledrejection", (e) => {
    sendRum("error", "ui.rejection", 0, false, String(e.reason || "unhandled rejection"));
  });
}
