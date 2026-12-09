// @ts-check
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
export const ROOT = resolve(HERE, "../../../..");
export const OUT_DIR = join(ROOT, ".cache/cdp");

/**
 * Terminate a spawned process (and its POSIX process group) cleanly, escalating to SIGKILL.
 * @param {import("node:child_process").ChildProcess} child
 * @param {number} [graceMs]
 */
async function stopChild(child, graceMs = 800) {
  if (child.exitCode !== null || child.signalCode !== null) {
    child.stdout?.destroy();
    child.stderr?.destroy();
    return;
  }

  /** @param {NodeJS.Signals} sig */
  const signalTree = (sig) => {
    if (process.platform !== "win32" && child.pid) {
      try {
        process.kill(-child.pid, sig);
        return;
      } catch {
        // Fall back to direct child signal.
      }
    }
    try {
      child.kill(sig);
    } catch {
      // Already exited.
    }
  };

  await new Promise((resolveDone) => {
    const timer = setTimeout(() => signalTree("SIGKILL"), graceMs);
    child.once("exit", () => {
      clearTimeout(timer);
      resolveDone(undefined);
    });
    signalTree("SIGTERM");
  });

  child.stdout?.destroy();
  child.stderr?.destroy();
}

/** @returns {string} */
export function findChromeBin() {
  const candidates = [
    process.env.CHROME_BIN,
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  ].filter(Boolean);
  for (const bin of candidates) {
    if (bin && existsSync(bin)) return bin;
  }
  return "";
}

/** @returns {string} */
function findExertBin() {
  if (process.env.EXERT_MCP_BIN && existsSync(process.env.EXERT_MCP_BIN)) {
    return process.env.EXERT_MCP_BIN;
  }
  const candidates = ["target/release-fast/exert-mcp", "target/release/exert-mcp", "target/debug/exert-mcp"].map(
    (rel) => join(ROOT, rel),
  );
  if (process.env.CARGO_TARGET_DIR) {
    candidates.push(join(process.env.CARGO_TARGET_DIR, "debug/exert-mcp"));
  }
  const found = candidates.filter((p) => existsSync(p)).sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
  return found[0] || "";
}

/**
 * @param {number} port
 * @param {number} [timeoutMs]
 * @returns {Promise<string>}
 */
async function waitForPageWsUrl(port, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/list`);
      if (res.ok) {
        /** @type {Array<{ type?: string, webSocketDebuggerUrl?: string }>} */
        const targets = await res.json();
        const page = targets.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
        if (page?.webSocketDebuggerUrl) return page.webSocketDebuggerUrl;
      }
    } catch {
      // Browser still booting.
    }
    await new Promise((r) => setTimeout(r, 60));
  }
  throw new Error(`Timed out waiting for CDP page target on port ${port}`);
}

/** @param {{ colorScheme?: 'light' | 'dark' }} [opts] */
export async function launchCdpSession(opts = {}) {
  const bin = findChromeBin();
  if (!bin) throw new Error("CHROME_NOT_FOUND");

  const userDataDir = mkdtempSync(join(tmpdir(), "exert-cdp-profile-"));
  const chrome = spawn(
    bin,
    [
      "--headless=new",
      "--no-sandbox",
      "--disable-gpu",
      "--disable-dev-shm-usage",
      "--disable-background-networking",
      "--disable-background-timer-throttling",
      "--disable-backgrounding-occluded-windows",
      "--disable-breakpad",
      "--disable-client-side-phishing-detection",
      "--disable-component-update",
      "--disable-default-apps",
      "--disable-extensions",
      "--disable-hang-monitor",
      "--disable-popup-blocking",
      "--disable-prompt-on-repost",
      "--disable-renderer-backgrounding",
      "--disable-sync",
      "--metrics-recording-only",
      "--mute-audio",
      "--no-first-run",
      "--no-default-browser-check",
      "--password-store=basic",
      "--use-mock-keychain",
      "--remote-debugging-port=0",
      `--user-data-dir=${userDataDir}`,
      "about:blank",
    ],
    {
      detached: process.platform !== "win32",
      env: {
        ...process.env,
        DBUS_SESSION_BUS_ADDRESS: "/dev/null",
      },
      stdio: ["ignore", "ignore", "pipe"],
    },
  );

  /** @type {number} */
  let port;
  try {
    port = await new Promise((resolvePort, reject) => {
      let stderr = "";
      let settled = false;
      const timer = setTimeout(() => {
        if (!settled) {
          settled = true;
          reject(new Error(`Chrome did not emit DevTools port:\n${stderr}`));
        }
      }, 10000);

      chrome.stderr.on("data", (chunk) => {
        const text = String(chunk);
        if (!settled) {
          stderr += text;
          const m = stderr.match(/DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//);
          if (m) {
            settled = true;
            clearTimeout(timer);
            resolvePort(Number(m[1]));
          }
        }
      });

      chrome.once("exit", (code) => {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          reject(new Error(`Chrome exited early (${code}):\n${stderr}`));
        }
      });
    });
  } catch (err) {
    await stopChild(chrome);
    rmSync(userDataDir, { recursive: true, force: true });
    throw err;
  }

  const wsUrl = await waitForPageWsUrl(port);
  const ws = new WebSocket(wsUrl);
  await new Promise((resolveOpen, reject) => {
    ws.addEventListener("open", () => resolveOpen(undefined), { once: true });
    ws.addEventListener("error", (e) => reject(new Error(`CDP WebSocket error: ${String(e)}`)), { once: true });
  });

  let nextId = 1;
  /** @type {Map<number, { resolve: (v: any) => void, reject: (e: Error) => void, timer: ReturnType<typeof setTimeout> }>} */
  const pending = new Map();
  /** @type {Map<string, Set<(ev: any) => void>>} */
  const listeners = new Map();
  /** @type {string[]} */
  const exceptions = [];

  /** @param {string} reason */
  const rejectAllPending = (reason) => {
    for (const [id, slot] of pending.entries()) {
      clearTimeout(slot.timer);
      pending.delete(id);
      slot.reject(new Error(reason));
    }
  };

  ws.addEventListener("close", () => rejectAllPending("CDP WebSocket closed"));
  ws.addEventListener("error", () => rejectAllPending("CDP WebSocket transport error"));

  ws.addEventListener("message", (msg) => {
    const data = JSON.parse(String(msg.data));
    if (data.id && pending.has(data.id)) {
      const slot = pending.get(data.id);
      pending.delete(data.id);
      if (slot) clearTimeout(slot.timer);
      if (data.error) slot?.reject(new Error(data.error.message || JSON.stringify(data.error)));
      else slot?.resolve(data.result);
      return;
    }
    if (data.method === "Runtime.exceptionThrown") {
      exceptions.push(data.params?.exceptionDetails?.text || JSON.stringify(data.params));
    }
    const fns = listeners.get(data.method);
    if (fns) {
      for (const fn of fns) fn(data.params);
    }
  });

  /** @param {string} method @param {Record<string, unknown>} [params] @param {number} [timeoutMs] */
  function send(method, params = {}, timeoutMs = 10000) {
    if (ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`CDP WebSocket not open for ${method}`));
    }
    const id = nextId++;
    return new Promise((resolveRes, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`CDP command timed out (${timeoutMs}ms): ${method}`));
      }, timeoutMs);
      pending.set(id, { resolve: resolveRes, reject, timer });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }

  /** @param {string} event @param {(ev: any) => void} fn */
  function on(event, fn) {
    let set = listeners.get(event);
    if (!set) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(fn);
  }

  /** @param {string} expression */
  async function evaluate(expression) {
    const res = await send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(res.exceptionDetails.text || JSON.stringify(res.exceptionDetails));
    }
    return res.result?.value;
  }

  /** @param {string} expr @param {number} [timeoutMs] */
  async function waitFor(expr, timeoutMs = 5000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (await evaluate(`Boolean(${expr})`)) return;
      await new Promise((r) => setTimeout(r, 40));
    }
    throw new Error(`waitFor timed out: ${expr}`);
  }

  /** @param {string} key @param {number} [modifiers] */
  async function pressKey(key, modifiers = 0) {
    await send("Input.dispatchKeyEvent", { type: "keyDown", key, modifiers });
    await send("Input.dispatchKeyEvent", { type: "keyUp", key, modifiers });
  }

  /** @param {string} slug */
  async function snap(slug) {
    mkdirSync(OUT_DIR, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(OUT_DIR, `${slug}.png`), Buffer.from(data, "base64"));
  }

  await send("Page.enable");
  await send("Runtime.enable");
  if (opts.colorScheme) {
    await send("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-color-scheme", value: opts.colorScheme }],
    });
  }

  async function close() {
    rejectAllPending("CDP session closing");
    try {
      ws.close();
    } catch {
      // Ignore close error.
    }
    await stopChild(chrome);
    rmSync(userDataDir, { recursive: true, force: true });
  }

  return { send, on, evaluate, waitFor, pressKey, snap, exceptions, close };
}

/** @returns {Promise<{ origin: string, dir: string, close: () => Promise<void> }>} */
export async function startWorkbenchServer() {
  const external = (process.env.PROBE_URL || "").replace(/\/+$/, "");
  if (external) return { origin: external, dir: "", close: async () => {} };

  const bin = findExertBin();
  if (!bin) throw new Error("Build exert-mcp first (`cargo build -p exert-mcp`)");

  const dir = mkdtempSync(join(tmpdir(), "exert-cdp-proj-"));
  writeFileSync(
    join(dir, ".exert.jsonl"),
    `${[
      '["builtin:v0"]',
      '[1,"law","sec/no-eval","gate","^src/.*\\\\.js$","^$","\\\\beval\\\\(","No eval","Use static code"]',
      '[1,"tool","ping","Echo test",{"msg":"string"},["echo","pong:{{msg}}"]]',
      '[1,"ratchet","bytes","src",20480]',
      '[1,"fact","bytes.max",0,20480]',
      '[1,"fact","cov.lines_bps",7000,10000]',
      '[1,"decision",1,"CDP smoke","Verify workbench via headless Chromium","Requires Chrome","2026-12-09"]',
    ].join("\n")}\n`,
  );

  const proc = spawn(bin, ["serve", "--http", dir], {
    detached: process.platform !== "win32",
    env: {
      ...process.env,
      EXERT_MCP_PORT: "0",
      EXERT_MCP_DASHBOARD_FILE: join(ROOT, ".cache/ui/exert-mcp-dashboard.html"),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  let errBuf = "";
  proc.stderr.on("data", (chunk) => {
    errBuf += String(chunk);
    if (errBuf.length > 8192) errBuf = errBuf.slice(-8192);
  });

  /** @type {string} */
  let origin;
  try {
    origin = await new Promise((resolveUrl, reject) => {
      let buf = "";
      let settled = false;
      const timer = setTimeout(() => {
        if (!settled) {
          settled = true;
          reject(new Error(`Timed out waiting for exert-mcp URL:\nstdout: ${buf}\nstderr: ${errBuf}`));
        }
      }, 8000);

      proc.stdout.on("data", (chunk) => {
        const text = String(chunk);
        if (!settled) {
          buf += text;
          const m = buf.match(/"url":"(http:\/\/127\.0\.0\.1:\d+)\/?"/);
          if (m) {
            settled = true;
            clearTimeout(timer);
            resolveUrl(m[1]);
          }
        }
      });

      proc.once("exit", (code) => {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          reject(new Error(`exert-mcp exited early (${code}):\nstdout: ${buf}\nstderr: ${errBuf}`));
        }
      });
    });
  } catch (err) {
    await stopChild(proc);
    rmSync(dir, { recursive: true, force: true });
    throw err;
  }

  return {
    origin,
    dir,
    async close() {
      await stopChild(proc);
      rmSync(dir, { recursive: true, force: true });
    },
  };
}

/** @param {Awaited<ReturnType<typeof launchCdpSession>>} cdp */
export async function attachSessionSpy(cdp) {
  /** @type {Map<string, { url: string, method: string, status?: number, failed?: string }>} */
  const calls = new Map();
  /** @type {Array<{ type: string, text: string }>} */
  const logs = [];

  await cdp.send("Network.enable");
  cdp.on("Runtime.consoleAPICalled", (ev) => {
    /** @type {Array<{ value?: unknown, description?: string }>} */
    const args = ev.args || [];
    const text = args.map((a) => (a.value !== undefined ? String(a.value) : a.description || "")).join(" ");
    logs.push({ type: ev.type || "log", text });
  });
  cdp.on("Network.requestWillBeSent", (ev) => {
    calls.set(ev.requestId, {
      url: ev.request?.url || "",
      method: ev.request?.method || "GET",
    });
  });
  cdp.on("Network.responseReceived", (ev) => {
    const entry = calls.get(ev.requestId);
    if (entry) entry.status = ev.response?.status;
  });
  cdp.on("Network.loadingFailed", (ev) => {
    const entry = calls.get(ev.requestId);
    if (entry) entry.failed = ev.errorText || "failed";
  });

  return {
    getCalls: () => [...calls.values()],
    getLogs: () => [...logs],
  };
}

/**
 * Audit horizontal overflow, leaked `[hidden]` elements, flex overlaps, and wrapped meta cells.
 * @param {Awaited<ReturnType<typeof launchCdpSession>>} cdp
 */
export async function auditViewport(cdp) {
  return await cdp.evaluate(`(() => {
    const overflowX = document.documentElement.scrollWidth - window.innerWidth;
    const leakedHidden = [...document.querySelectorAll('[hidden]')]
      .filter((el) => getComputedStyle(el).display !== 'none')
      .map((el) => el.id || el.tagName + ':' + (el.textContent || '').trim().slice(0, 28));
    const controls = [...document.querySelectorAll('button, input, [role="switch"], [role="tab"]')]
      .filter((el) => !el.closest('[hidden]') && getComputedStyle(el).display !== 'none')
      .map((el) => ({ label: (el.textContent || el.id || el.tagName).trim().slice(0, 24), r: el.getBoundingClientRect() }))
      .filter((c) => c.r.width > 2 && c.r.height > 2);
    const overlaps = [];
    for (let i = 0; i < controls.length; i++) {
      for (let j = i + 1; j < controls.length; j++) {
        const a = controls[i].r;
        const b = controls[j].r;
        const ox = Math.min(a.right, b.right) - Math.max(a.left, b.left);
        const oy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
        if (ox > 2 && oy > 2) overlaps.push(controls[i].label + ' <> ' + controls[j].label);
      }
    }
    const wrappedMeta = [...document.querySelectorAll('[data-row] time, [data-row] [data-ref="source"], [data-row] [data-ref="bounds"]')]
      .filter((el) => !el.closest('[hidden]'))
      .filter((el) => el.getClientRects().length > 1)
      .map((el) => (el.textContent || '').trim());
    return { overflowX, leakedHidden, overlaps, wrappedMeta, visibleControls: controls.length };
  })()`);
}
