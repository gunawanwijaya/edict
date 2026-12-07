// @ts-check

import { h, signal } from "./dom.js";

/**
 * @typedef {"auto" | "dark" | "light"} ThemeMode
 * @typedef {import("./api.js").MetaResp} MetaResp
 * @typedef {import("./api.js").RowCoord} RowCoord
 * @typedef {import("./api.js").EdictResp} EdictResp
 * @typedef {import("./api.js").McpTool} McpTool
 * @typedef {import("./diff.js").StagedEdit} StagedEdit
 * @typedef {{ status: "idle" | "running" | "ok" | "error", latency: string, output: string }} SimState
 * @typedef {{ open: boolean, mode: "insert" | "replace", source: string, line: number, origRaw: string, raw: string }} ComposerState
 */

const THEME_KEY = "edict.theme";
const CVD_KEY = "edict.cvd";
const STAGED_KEY = "edict.staged";
let insertSeq = 1;

/** @type {readonly ThemeMode[]} */
export const THEME_ORDER = ["light", "auto", "dark"];
export const SHORTCUT_LABEL = /Mac|iPhone|iPad/.test(navigator.userAgent ?? "") ? "⌘K" : "Ctrl K";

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

export const state = {
  theme: signal(readTheme()),
  cvd: signal(readCvd()),
  tab: signal(/** @type {"overview" | "sim"} */ ("overview")),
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
      root_file: ".edict.jsonl",
      laws: [],
      gates: [],
      ratchets: [],
      tools: [],
      upstreams: [],
      decisions: [],
      raw_lines: 0,
    }),
  ),
  staged: signal(/** @type {Record<string, StagedEdit>} */ ({})),
  composer: signal(
    /** @type {ComposerState} */ ({
      open: false,
      mode: "insert",
      source: ".edict.jsonl",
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
  state.stageNote.set("Draft saved locally");
  state.staged.set(nextMap);
  writeSavedStaged(state.edict.get().fingerprint ?? "", nextMap);
}

const activeRoot = () => state.edict.get().root_file ?? ".edict.jsonl";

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
  state.stageNote.set("Draft saved locally");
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
  return h("#io-switch", {
    "aria-label": `Toggle ${label}`,
    "aria-checked": isOn,
    "data-active": isOn,
    "data-staged": isStaged,
    on: { click: () => stageRow(row, eff.get() === 1 ? 0 : 1) },
  });
}
