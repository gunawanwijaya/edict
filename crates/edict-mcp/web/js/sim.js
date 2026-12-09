// @ts-check

import { h, signal } from "./dom.js";
import { state, THEME_ORDER } from "./state.js";

const JSON_TOKEN_RE =
  /("(?:\\u[\da-fA-F]{4}|\\[^u]|[^\\"])*"(\s*:)?|\b(?:true|false|null)\b|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|[{}[\],:])/g;

/**
 * @param {string} kind
 * @param {string} text
 */
function makeTok(kind, text) {
  return h("#c-tok", null, { tok: { text, "data-tok": kind } });
}

/**
 * Tokenize JSON text into cloned `<span data-tok="...">` nodes (strict-CSP safe).
 * @param {string} text
 * @returns {DocumentFragment}
 */
export function highlightJson(text) {
  const frag = document.createDocumentFragment();
  const trimmed = text.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) {
    frag.append(document.createTextNode(text));
    return frag;
  }
  let last = 0;
  for (const m of text.matchAll(JSON_TOKEN_RE)) {
    const idx = m.index ?? 0;
    if (idx > last) frag.append(document.createTextNode(text.slice(last, idx)));
    const raw = m[0];
    if (raw.startsWith('"')) {
      if (m[2]) {
        const colonIdx = raw.lastIndexOf(":");
        frag.append(makeTok("key", raw.slice(0, colonIdx)), makeTok("punc", raw.slice(colonIdx)));
      } else {
        frag.append(makeTok("str", raw));
      }
    } else if (raw === "true" || raw === "false") {
      frag.append(makeTok("bool", raw));
    } else if (raw === "null") {
      frag.append(makeTok("null", raw));
    } else if (/^[{}[\],:]$/.test(raw)) {
      frag.append(makeTok("punc", raw));
    } else {
      frag.append(makeTok("num", raw));
    }
    last = idx + raw.length;
  }
  if (last < text.length) frag.append(document.createTextNode(text.slice(last)));
  if (text.endsWith("\n")) frag.append(document.createTextNode(" "));
  return frag;
}

/**
 * Extract `result.content[].text` from a JSON-RPC response and normalize each entry into JSONL rows.
 * @param {string} rawOutput
 * @returns {string[]}
 */
function extractJsonlRows(rawOutput) {
  /** @type {string[]} */
  const rows = [];
  let parsed;
  try {
    parsed = JSON.parse(rawOutput);
  } catch {
    return rows;
  }
  const content = parsed?.result?.content;
  if (!Array.isArray(content)) return rows;
  for (const item of content) {
    const rawText = item?.text;
    if (typeof rawText !== "string") continue;
    const text = rawText.trim();
    if (!text) continue;
    try {
      const val = JSON.parse(text);
      if (Array.isArray(val)) {
        for (const el of val) rows.push(JSON.stringify(el));
      } else {
        rows.push(JSON.stringify(val, null, 2));
      }
      continue;
    } catch {}
    const lines = text
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean);
    const allJson =
      lines.length > 1 &&
      lines.every((l) => {
        try {
          JSON.parse(l);
          return true;
        } catch {
          return false;
        }
      });
    if (allJson) {
      for (const l of lines) rows.push(JSON.stringify(JSON.parse(l)));
    } else {
      rows.push(text);
    }
  }
  return rows;
}

/**
 * @param {string} name
 * @param {(name: string) => void} onSelect
 */
function renderToolRadio(name, onSelect) {
  return h("#c-radio-pill", null, {
    btn: {
      "aria-pressed": signal.derived([state.selectedTool], () =>
        state.selectedTool.get() === name ? "true" : "false",
      ),
      on: { click: () => onSelect(name) },
    },
    label: name,
  });
}

export function focusFilter() {
  state.tab.set("overview");
  const el = document.querySelector('[data-ref="filter-input"]');
  if (el instanceof HTMLInputElement) {
    el.focus();
    el.select();
  }
}

/** @param {{ onSave: () => void, onReload: () => void }} handlers */
export function bindGlobalKeys(handlers) {
  document.addEventListener("keydown", (e) => {
    const target = e.target;
    const inEditable =
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      return focusFilter();
    }
    if (e.key === "/" && !e.ctrlKey && !e.metaKey && !e.altKey && !inEditable) {
      e.preventDefault();
      return focusFilter();
    }
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && Object.keys(state.staged.get()).length > 0) {
      e.preventDefault();
      return handlers.onSave();
    }
    if (!e.altKey || e.ctrlKey || e.metaKey) return;
    const k = e.key.toLowerCase();
    if (k === "1") state.tab.set("overview");
    else if (k === "2") state.tab.set("sim");
    else if (k === "r") handlers.onReload();
    else if (k === "t") {
      state.theme.set(THEME_ORDER[(THEME_ORDER.indexOf(state.theme.get()) + 1) % 3]);
    } else if (k === "c") state.cvd.set(!state.cvd.get());
    else return;
    e.preventDefault();
  });
}

/**
 * @param {(e: SubmitEvent) => void} onSubmit
 * @param {(name: string) => void} onSelectTool
 */
export function buildSim(onSubmit, onSelectTool) {
  const s = state;
  const contentRows = signal.derived([s.sim], () => extractJsonlRows(s.sim.get().output));

  return h("#v-sim", null, {
    "sim-tools": signal.derived([s.mcpTools], () => {
      const tools = s.mcpTools.get();
      if (tools.length === 0) {
        return [h("#c-empty-code", null, { msg: "No MCP tools available (stdio mode)" })];
      }
      return tools.map((t) => renderToolRadio(t.name, onSelectTool));
    }),
    "sim-desc": signal.derived([s.mcpTools, s.selectedTool], () => {
      const t = s.mcpTools.get().find((x) => x.name === s.selectedTool.get());
      return t?.description || "Select a tool to inspect its schema.";
    }),
    "sim-args-hl": signal.derived([s.argsText], () => [highlightJson(s.argsText.get())]),
    "sim-args": {
      value: s.argsText,
      on: {
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLTextAreaElement) s.argsText.set(e.target.value);
        },
        scroll: (/** @type {Event} */ e) => {
          if (!(e.target instanceof HTMLTextAreaElement)) return;
          const hl = e.target.previousElementSibling;
          if (hl instanceof HTMLElement) hl.scrollTop = e.target.scrollTop;
        },
      },
    },
    "sim-form": { on: { submit: onSubmit } },
    "sim-run": { disabled: signal.derived([s.meta], () => !s.meta.get().mcp_http) },
    "sim-latency": signal.derived([s.sim], () => s.sim.get().latency),
    "sim-status": {
      text: signal.derived([s.sim], () => s.sim.get().status),
      "data-state": signal.derived([s.sim], () => s.sim.get().status),
    },
    "sim-content": {
      hidden: signal.derived([contentRows], () => contentRows.get().length === 0),
      children: signal.derived([contentRows], () =>
        contentRows.get().map((row) => h("#c-jsonl-row", null, { row: [highlightJson(row)] })),
      ),
    },
    "sim-output": signal.derived([s.sim], () => [highlightJson(s.sim.get().output)]),
  });
}

/**
 * Build starter JSON arguments from an MCP tool inputSchema.
 * @param {import("./api.js").McpTool | undefined} tool
 * @returns {string}
 */
export function buildStarterArgsForTool(tool) {
  const props = tool?.inputSchema?.properties;
  if (!props || typeof props !== "object") return "{}";
  /** @type {Record<string, unknown>} */
  const sample = {};
  for (const [k, schema] of Object.entries(props)) {
    const ty = schema && typeof schema === "object" && "type" in schema ? String(schema.type) : "string";
    if (ty === "array") sample[k] = [];
    else if (ty === "integer" || ty === "number") sample[k] = 1;
    else if (ty === "boolean") sample[k] = false;
    else if (ty === "object") sample[k] = {};
    else sample[k] = "";
  }
  return JSON.stringify(sample, null, 2);
}

/**
 * Copy simulator output text to clipboard if available.
 * @param {string} text
 * @returns {Promise<boolean>}
 */
export async function copySimOutput(text) {
  if (!text) return false;
  try {
    await navigator.clipboard?.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/**
 * Attach starter-args reset and output copy handlers to a rendered simulator container.
 * @param {ParentNode | null | undefined} root
 * @param {{
 *   getSelectedTool: () => import("./api.js").McpTool | undefined,
 *   setArgsText: (val: string) => void,
 *   getOutputText: () => string,
 * }} opts
 */
export function bindSimulatorExtras(root, { getSelectedTool, setArgsText, getOutputText }) {
  if (!root) return;
  const resetBtn = root.querySelector('[data-ref="sim-reset-args"]');
  if (resetBtn instanceof HTMLElement && !resetBtn.dataset.wired) {
    resetBtn.dataset.wired = "1";
    resetBtn.addEventListener("click", () => {
      setArgsText(buildStarterArgsForTool(getSelectedTool()));
    });
  }
  const copyBtn = root.querySelector('[data-ref="sim-copy"]');
  const statusEl = root.querySelector('[data-ref="sim-copy-status"]');
  if (copyBtn instanceof HTMLElement && !copyBtn.dataset.wired) {
    copyBtn.dataset.wired = "1";
    copyBtn.addEventListener("click", async () => {
      const ok = await copySimOutput(getOutputText());
      if (statusEl instanceof HTMLElement) {
        statusEl.textContent = ok ? "Copied" : "Copy unavailable";
      }
    });
  }
}
