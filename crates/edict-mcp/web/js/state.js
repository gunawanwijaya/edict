// @ts-check

import { postRpc } from "./api.js";
import { h, signal } from "./dom.js";
import { buildStarterArgsForTool } from "./sim.js";

/**
 * @typedef {"auto" | "dark" | "light"} ThemeMode
 * @typedef {"categorized" | "sorted"} ViewMode
 * @typedef {import("./api.js").MetaResp} MetaResp
 * @typedef {import("./api.js").RowCoord} RowCoord
 * @typedef {import("./api.js").EdictResp} EdictResp
 * @typedef {import("./api.js").McpTool} McpTool
 * @typedef {import("./diff.js").StagedEdit} StagedEdit
 * @typedef {{ status: "idle" | "running" | "ok" | "error", latency: string, output: string }} SimState
 * @typedef {{ open: boolean, mode: "insert" | "replace", source: string, line: number, origRaw: string, raw: string }} ComposerState
 * @typedef {{ running: boolean, state: "idle" | "ok" | "warn" | "error", badge: string, summary: string, status: string, detail: string }} StageDryRunState
 */

const THEME_KEY = "edict.theme";
const CVD_KEY = "edict.cvd";
const STAGED_KEY = "edict.staged";
const TAB_KEY = "edict.tab";
let insertSeq = 1;

/** @type {readonly ThemeMode[]} */
export const THEME_ORDER = ["light", "auto", "dark"];
export const SHORTCUT_LABEL = /Mac|iPhone|iPad/.test(navigator.userAgent ?? "") ? "⌘K" : "Ctrl K";

/** @type {Record<string, string>} */
export const ROW_TEMPLATES = {
  law: '[0,"law","domain/rule-id","gate","^src/.*","^$","TODO","Short title","How to remediate"]',
  gate: '[0,"gate","test-suite",["cargo","test","--quiet"],120]',
  ratchet: '[0,"ratchet","bytes","crates/edict-mcp/src",20480]',
  fact: '[0,"fact","cov.lines_bps",7000,10000]',
  tool: '[0,"tool","my-tool","Describe tool",{"arg":"string"},["echo","{{arg}}"]]',
  upstream: '[0,"upstream","my-mcp","Upstream MCP",["npx","-y","@scope/mcp"],["tool_name"]]',
  decision: '[0,"decision",1,"Short summary","Why this choice","Tradeoffs","2026-12-09"]',
};

/** @returns {ThemeMode} */
function readTheme() {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === "dark" || v === "light" || v === "auto") return v;
  } catch {}
  return "auto";
}

/** @returns {boolean} */
function readCvd() {
  try {
    return localStorage.getItem(CVD_KEY) === "on";
  } catch {
    return false;
  }
}

/** @returns {"overview" | "sim"} */
function loadTab() {
  try {
    return localStorage.getItem(TAB_KEY) === "sim" ? "sim" : "overview";
  } catch {
    return "overview";
  }
}

/** @param {string} fp @param {Record<string, StagedEdit>} edits */
export function writeSavedStaged(fp, edits) {
  try {
    if (Object.keys(edits).length === 0) localStorage.removeItem(STAGED_KEY);
    else localStorage.setItem(STAGED_KEY, JSON.stringify({ fingerprint: fp, edits }));
  } catch {}
}

/** @param {EdictResp} d */
function allRows(d) {
  return [
    ...(d.laws ?? []),
    ...(d.gates ?? []),
    ...(d.ratchets ?? []),
    ...(d.facts ?? []),
    ...(d.tools ?? []),
    ...(d.upstreams ?? []),
    ...(d.decisions ?? []),
  ];
}

/** @param {EdictResp} data @returns {{ restored: Record<string, StagedEdit>, dropped: boolean }} */
export function restoreSavedStaged(data) {
  try {
    const raw = localStorage.getItem(STAGED_KEY);
    if (!raw) return { restored: {}, dropped: false };
    const parsed = JSON.parse(raw);
    const saved = parsed?.edits && typeof parsed.edits === "object" ? parsed.edits : {};
    /** @type {Record<string, RowCoord>} */
    const live = {};
    for (const r of allRows(data)) if (r.line > 0) live[`${r.source}:${r.line}`] = r;
    /** @type {Record<string, StagedEdit>} */
    const restored = {};
    let dropped = false;
    for (const [k, e] of Object.entries(saved)) {
      if (e.op === "insert") {
        restored[k] = e;
        continue;
      }
      const row = live[k];
      if (!row || (parsed.fingerprint !== data.fingerprint && row.raw !== e.raw)) {
        dropped = true;
        continue;
      }
      restored[k] = e;
    }
    writeSavedStaged(data.fingerprint ?? "", restored);
    return { restored, dropped };
  } catch {
    return { restored: {}, dropped: false };
  }
}

/** @returns {StageDryRunState} */
function emptyDryRun() {
  return { running: false, state: "idle", badge: "", summary: "", status: "", detail: "" };
}

export const state = {
  theme: signal(readTheme()),
  cvd: signal(readCvd()),
  tab: signal(loadTab()),
  viewMode: signal(/** @type {ViewMode} */ ("categorized")),
  query: signal(""),
  meta: signal(
    /** @type {MetaResp} */ ({
      project: "",
      mode: "...",
      mcp_http: false,
      vcs: "...",
      dirty: false,
    }),
  ),
  edict: signal(
    /** @type {EdictResp} */ ({
      schema: "",
      root_file: ".edict-mcp.jsonl",
      laws: [],
      gates: [],
      ratchets: [],
      facts: [],
      tools: [],
      upstreams: [],
      decisions: [],
      raw_lines: 0,
    }),
  ),
  staged: signal(/** @type {Record<string, StagedEdit>} */ ({})),
  stageDryRun: signal(/** @type {StageDryRunState} */ (emptyDryRun())),
  composer: signal(
    /** @type {ComposerState} */ ({
      open: false,
      mode: "insert",
      source: ".edict-mcp.jsonl",
      line: 0,
      origRaw: "",
      raw: "",
    }),
  ),
  saving: signal(false),
  stageNote: signal("Draft saved locally"),
  mcpTools: signal(/** @type {McpTool[]} */ ([])),
  selectedTool: signal(""),
  argsText: signal("{}"),
  sim: signal(
    /** @type {SimState} */ ({
      status: "idle",
      latency: "",
      output: "Select a tool and run tools/call to inspect the live JSON-RPC response.",
    }),
  ),
};

/** @param {ThemeMode} mode */
export function applyTheme(mode) {
  if (mode === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = mode;
  try {
    localStorage.setItem(THEME_KEY, mode);
  } catch {}
}

/** @param {boolean} enabled */
export function applyCvd(enabled) {
  if (enabled) document.documentElement.dataset.cvd = "on";
  else delete document.documentElement.dataset.cvd;
  try {
    localStorage.setItem(CVD_KEY, enabled ? "on" : "off");
  } catch {}
}

/** @param {Record<string, StagedEdit>} nextMap */
function commitStaged(nextMap) {
  state.stageDryRun.set(emptyDryRun());
  state.stageNote.set("Draft saved locally");
  state.staged.set(nextMap);
  writeSavedStaged(state.edict.get().fingerprint ?? "", nextMap);
}

const activeRoot = () => state.edict.get().root_file ?? ".edict-mcp.jsonl";

/** @param {RowCoord} row @param {number} next */
export function stageRow(row, next) {
  const cur = { ...state.staged.get() };
  if (!row.line) {
    const key = `seed:${row.raw}`;
    const rawOut = row.raw.replace(/^\[\s*[01]/, `[${next}`);
    cur[key] = {
      key,
      op: "insert",
      source: row.source || activeRoot(),
      line: 0,
      raw: rawOut,
      nextRaw: rawOut,
      next,
    };
    return commitStaged(cur);
  }
  const key = `${row.source}:${row.line}`;
  const orig = row.toggle !== 0 ? 1 : 0;
  if (next === orig) delete cur[key];
  else
    cur[key] = {
      key,
      op: "toggle",
      source: row.source,
      line: row.line,
      orig,
      next,
      raw: row.raw,
    };
  commitStaged(cur);
}

/** @param {RowCoord} row */
export function stageDeleteRow(row) {
  if (!row.line) return;
  const key = `${row.source}:${row.line}`;
  const cur = { ...state.staged.get() };
  if (cur[key]?.op === "delete") delete cur[key];
  else
    cur[key] = {
      key,
      op: "delete",
      source: row.source,
      line: row.line,
      raw: row.raw,
    };
  commitStaged(cur);
}

/**
 * Stage an insert (positional when insertLine >= 2, append-only when 0).
 * @param {string} rawText
 * @param {number} [insertLine]
 */
export function stageInsertRow(rawText, insertLine = 0) {
  const trimmed = rawText.trim();
  if (!trimmed.startsWith("[")) return state.stageNote.set("Row must start with [0, or [1,");
  const cur = { ...state.staged.get() };
  const key = insertLine >= 2 ? `ins:${insertLine}:${insertSeq++}` : `ins:${insertSeq++}`;
  cur[key] = {
    key,
    op: "insert",
    source: activeRoot(),
    line: insertLine >= 2 ? insertLine : 999999 + insertSeq,
    ...(insertLine >= 2 ? { insertLine } : {}),
    raw: trimmed,
    nextRaw: trimmed,
  };
  commitStaged(cur);
}

/** @param {string} rawText */
export function stageComposerSubmit(rawText) {
  const trimmed = rawText.trim();
  if (!trimmed.startsWith("[")) return state.stageNote.set("Row must start with [0, or [1,");
  const c = state.composer.get();
  const cur = { ...state.staged.get() };
  if (c.mode === "replace" && c.line > 0) {
    const key = `${c.source}:${c.line}`;
    if (trimmed === c.origRaw) delete cur[key];
    else
      cur[key] = {
        key,
        op: "replace",
        source: c.source,
        line: c.line,
        raw: c.origRaw,
        nextRaw: trimmed,
      };
  } else {
    const key = `ins:${insertSeq++}`;
    cur[key] = {
      key,
      op: "insert",
      source: activeRoot(),
      line: 999999 + insertSeq,
      raw: trimmed,
      nextRaw: trimmed,
    };
  }
  state.composer.set({ ...c, open: false });
  commitStaged(cur);
}

export function stageAllPresets() {
  const cur = { ...state.staged.get() };
  const root = activeRoot();
  for (const r of allRows(state.edict.get()))
    cur[`seed:${r.raw}`] = {
      key: `seed:${r.raw}`,
      op: "insert",
      source: root,
      line: 0,
      raw: r.raw,
      nextRaw: r.raw,
    };
  commitStaged(cur);
}

export function discardStaged() {
  state.staged.set({});
  writeSavedStaged("", {});
  state.stageDryRun.set(emptyDryRun());
  state.stageNote.set("Draft saved locally");
}

/**
 * Extract candidate JSONL row strings for staged changes without mutating or saving.
 * @param {StagedEdit[]} edits
 * @returns {string[]}
 */
function candidateDryRunRows(edits) {
  /** @type {string[]} */
  const rows = [];
  for (const e of edits) {
    if (e.op === "delete") continue;
    if (e.op === "insert" || e.op === "replace") {
      const rawLine = (e.nextRaw || e.raw || "").trim();
      if (rawLine) rows.push(rawLine);
    } else if (e.op === "toggle" && e.raw) {
      const nextToggle = typeof e.next === "number" ? e.next : e.raw.trim().startsWith("[1") ? 0 : 1;
      rows.push(e.raw.trim().replace(/^\[\s*[01]/, `[${nextToggle}`));
    }
  }
  return rows;
}

/**
 * Parse dry_run_store JSON output into a pass/fail badge and issue count summary.
 * @param {string} rawText
 * @param {boolean} isToolError
 * @returns {{ badge: string, summary: string, state: "ok" | "warn" | "error", formatted: string }}
 */
function parseDryRunReport(rawText, isToolError) {
  const trimmed = rawText.trim();
  if (!trimmed) {
    return {
      badge: isToolError ? "FAIL" : "PASS",
      summary: isToolError ? "Reported issues" : "0 violations",
      state: isToolError ? "warn" : "ok",
      formatted: "",
    };
  }

  /** @type {unknown} */
  let parsed = null;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return {
      badge: isToolError ? "FAIL" : "PASS",
      summary: isToolError ? "Reported issues" : "Text report",
      state: isToolError ? "warn" : "ok",
      formatted: trimmed,
    };
  }

  if (!parsed || typeof parsed !== "object") {
    return {
      badge: isToolError ? "FAIL" : "PASS",
      summary: "0 violations",
      state: isToolError ? "warn" : "ok",
      formatted: JSON.stringify(parsed, null, 2),
    };
  }

  const obj = /** @type {Record<string, unknown>} */ (parsed);
  const countVal = (/** @type {unknown} */ v) => {
    if (Array.isArray(v)) return v.length;
    if (typeof v === "number" && Number.isFinite(v)) return v;
    if (v && typeof v === "object") return Object.keys(v).length;
    return 0;
  };

  const violations =
    countVal(obj.compile_errors) ||
    countVal(obj.gate_violations) ||
    countVal(obj.violations) ||
    countVal(obj.law_violations) ||
    countVal(obj.errors);
  const breaches = countVal(obj.ratchet_breaches) || countVal(obj.breaches);
  const advisories = countVal(obj.advisories) || countVal(obj.warnings);

  const explicitPass =
    typeof obj.passed === "boolean"
      ? obj.passed
      : typeof obj.ok === "boolean"
        ? obj.ok
        : typeof obj.valid === "boolean"
          ? obj.valid
          : null;

  const failed = isToolError || explicitPass === false || violations > 0 || breaches > 0;
  /** @type {string[]} */
  const counts = [`${violations} ${violations === 1 ? "violation" : "violations"}`];
  if (breaches > 0) counts.push(`${breaches} ${breaches === 1 ? "breach" : "breaches"}`);
  if (advisories > 0) counts.push(`${advisories} ${advisories === 1 ? "advisory" : "advisories"}`);

  return {
    badge: failed ? "FAIL" : "PASS",
    summary: counts.join(" · "),
    state: failed ? (violations > 0 || breaches > 0 || isToolError ? "error" : "warn") : "ok",
    formatted: JSON.stringify(parsed, null, 2),
  };
}

/** @returns {Promise<void>} */
export async function runDryRunStaged() {
  const edits = Object.values(state.staged.get()).sort((a, b) => a.source.localeCompare(b.source) || a.line - b.line);
  if (edits.length === 0) return;

  if (!state.meta.get().mcp_http) {
    state.stageDryRun.set({
      running: false,
      state: "warn",
      badge: "WARN",
      summary: "MCP HTTP offline",
      status: "Dry-run requires MCP HTTP endpoint",
      detail: "mcp_http is offline in current session.",
    });
    return;
  }

  state.stageDryRun.set({
    running: true,
    state: "idle",
    badge: "RUN",
    summary: "",
    status: "Running edict_dry_run...",
    detail: "",
  });
  const rows = candidateDryRunRows(edits);

  try {
    const res = await postRpc("tools/call", {
      name: "edict_dry_run",
      arguments: {
        rows,
        max_files: 100,
      },
    });

    if (!res.ok || res.data?.error) {
      const errMsg = res.data?.error?.message || (res.ok ? "RPC error" : "HTTP error");
      state.stageDryRun.set({
        running: false,
        state: "error",
        badge: "FAIL",
        summary: "RPC / HTTP error",
        status: `Dry-run failed (${res.ms}ms)`,
        detail: errMsg,
      });
      return;
    }

    const result = res.data?.result;
    const isErr = Boolean(result?.isError);
    const contentText = Array.isArray(result?.content)
      ? result.content
          .map((/** @type {{ text?: string }} */ c) => c?.text ?? "")
          .filter(Boolean)
          .join("\n")
      : "";
    const detail = contentText || JSON.stringify(result ?? res.data, null, 2);

    const report = parseDryRunReport(contentText, isErr);
    const deleteNote = hasDeleteEdits
      ? "Note: edict_dry_run validates candidate rows to ingest and does not model row deletions."
      : "";

    state.stageDryRun.set({
      running: false,
      state: report.state,
      badge: report.badge,
      summary: [report.summary, deleteNote].filter(Boolean).join(" · "),
      status: `${isErr ? "Dry-run reported issues" : "Dry-run complete"} (${res.ms}ms)`,
      detail: deleteNote ? `${deleteNote}\n\n${report.formatted || detail}` : report.formatted || detail,
    });
  } catch (err) {
    state.stageDryRun.set({
      running: false,
      state: "error",
      badge: "FAIL",
      summary: "Request error",
      status: "Dry-run error",
      detail: err instanceof Error ? err.message : String(err),
    });
  }
}
/** @param {RowCoord} row @param {string} label */
export function renderSwitch(row, label) {
  const key = row.line ? `${row.source}:${row.line}` : `seed:${row.raw}`;
  const eff = signal.derived([state.staged], () => {
    const st = state.staged.get()[key];
    return st && typeof st.next === "number" ? st.next : row.toggle !== 0 ? 1 : 0;
  });
  const isStaged = signal.derived([state.staged], () => Boolean(state.staged.get()[key]));
  const isOn = signal.derived([eff], () => eff.get() === 1);
  return h("#c-io-switch", {
    "aria-label": `Toggle ${label}`,
    "aria-checked": isOn,
    "data-active": isOn,
    "data-staged": isStaged,
    on: { click: () => stageRow(row, eff.get() === 1 ? 0 : 1) },
  });
}

state.tab.sub((v) => {
  try {
    localStorage.setItem(TAB_KEY, v);
  } catch {}
});
let lastSimToolName = "";
state.selectedTool.sub((toolName) => {
  if (!toolName || toolName === lastSimToolName) return;
  lastSimToolName = toolName;
  const match = state.mcpTools.get().find((t) => t.name === toolName);
  state.argsText.set(buildStarterArgsForTool(match));
});
