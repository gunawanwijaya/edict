// @ts-check
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
export const ROOT = resolve(HERE, "../../../..");
export const OUT_DIR = join(ROOT, ".cache/cdp");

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
function findEdictBin() {
  if (process.env.EDICT_MCP_BIN && existsSync(process.env.EDICT_MCP_BIN)) {
    return process.env.EDICT_MCP_BIN;
  }
  const found = ["target/release-fast/edict-mcp", "target/debug/edict-mcp", "target/release/edict-mcp"]
    .map((rel) => join(ROOT, rel))
    .filter((p) => existsSync(p))
    .sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs);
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
    await new Promise((r) => setTimeout(r, 80));
  }
  throw new Error(`Timed out waiting for CDP page target on port ${port}`);
}

/** @param {{ colorScheme?: 'light' | 'dark' }} [opts] */
export async function launchCdpSession(opts = {}) {
  const bin = findChromeBin();
  if (!bin) throw new Error("CHROME_NOT_FOUND");

  const userDataDir = mkdtempSync(join(tmpdir(), "edict-cdp-profile-"));
  const chrome = spawn(
    bin,
    [
      "--headless=new",
      "--no-sandbox",
      "--disable-gpu",
      "--disable-dev-shm-usage",
      "--no-first-run",
      "--no-default-browser-check",
      "--remote-debugging-port=0",
      `--user-data-dir=${userDataDir}`,
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );

  const port = await new Promise((resolvePort, reject) => {
    let stderr = "";
    const timer = setTimeout(() => reject(new Error(`Chrome did not emit DevTools port:\n${stderr}`)), 8000);
    chrome.stderr.on("data", (chunk) => {
      stderr += String(chunk);
      const m = stderr.match(/DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//);
      if (m) {
        clearTimeout(timer);
        resolvePort(Number(m[1]));
      }
    });
    chrome.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Chrome exited early (${code}):\n${stderr}`));
    });
  });

  const wsUrl = await waitForPageWsUrl(port);
  const ws = new WebSocket(wsUrl);
  await new Promise((resolveOpen, reject) => {
    ws.addEventListener("open", () => resolveOpen(undefined), { once: true });
    ws.addEventListener("error", (e) => reject(e), { once: true });
  });

  let nextId = 1;
  /** @type {Map<number, { resolve: (v: any) => void, reject: (e: Error) => void }>} */
  const pending = new Map();
  /** @type {Map<string, Set<(ev: any) => void>>} */
  const listeners = new Map();
  /** @type {string[]} */
  const exceptions = [];

  ws.addEventListener("message", (msg) => {
    const data = JSON.parse(String(msg.data));
    if (data.id && pending.has(data.id)) {
      const slot = pending.get(data.id);
      pending.delete(data.id);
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

  /** @param {string} method @param {Record<string, unknown>} [params] */
  function send(method, params = {}) {
    const id = nextId++;
    return new Promise((resolveRes, reject) => {
      pending.set(id, { resolve: resolveRes, reject });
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
    try {
      ws.close();
    } catch {
      // Ignore close error.
    }
    chrome.kill("SIGTERM");
    await new Promise((r) => setTimeout(r, 100));
    rmSync(userDataDir, { recursive: true, force: true });
  }

  return { send, on, evaluate, waitFor, pressKey, snap, exceptions, close };
}

/** @returns {Promise<{ origin: string, dir: string, close: () => Promise<void> }>} */
export async function startWorkbenchServer() {
  const external = (process.env.PROBE_URL || "").replace(/\/+$/, "");
  if (external) return { origin: external, dir: "", close: async () => {} };

  const bin = findEdictBin();
  if (!bin) throw new Error("Build edict-mcp first (`cargo build -p edict-mcp`)");

  const dir = mkdtempSync(join(tmpdir(), "edict-cdp-proj-"));
  writeFileSync(
    join(dir, ".edict.jsonl"),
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
    env: {
      ...process.env,
      EDICT_MCP_DASHBOARD_FILE: join(ROOT, ".cache/ui/edict-mcp-dashboard.html"),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  const origin = await new Promise((resolveUrl, reject) => {
    let buf = "";
    const timer = setTimeout(() => reject(new Error(`Timed out waiting for edict-mcp URL:\n${buf}`)), 6000);
    proc.stdout.on("data", (chunk) => {
      buf += String(chunk);
      const m = buf.match(/"url":"(http:\/\/127\.0\.0\.1:\d+)\/?"/);
      if (m) {
        clearTimeout(timer);
        resolveUrl(m[1]);
      }
    });
    proc.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`edict-mcp exited early (${code}):\n${buf}`));
    });
  });

  return {
    origin,
    dir,
    async close() {
      proc.kill("SIGTERM");
      await new Promise((r) => setTimeout(r, 150));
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
