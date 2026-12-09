// @ts-check

import { h, signal } from "./dom.js";
import { highlightJson } from "./sim.js";

const NEWLINE_RE = /[\r\n]/;

/**
 * @typedef {{ slot: number, label: string, type: "text" | "mono" | "select", options?: string[] }} FieldSpec
 */

/** @type {Record<string, FieldSpec[]>} */
const KIND_SCHEMAS = {
  law: [
    { slot: 2, label: "ID", type: "mono" },
    { slot: 3, label: "Severity", type: "select", options: ["gate", "advisory"] },
    { slot: 4, label: "Include", type: "mono" },
    { slot: 5, label: "Exclude", type: "mono" },
    { slot: 6, label: "Pattern", type: "mono" },
    { slot: 7, label: "Message", type: "text" },
  ],
  gate: [
    { slot: 2, label: "ID", type: "mono" },
    { slot: 3, label: "Command", type: "mono" },
    { slot: 4, label: "Timeout (s)", type: "mono" },
  ],
  ratchet: [
    { slot: 2, label: "Kind", type: "mono" },
    { slot: 3, label: "File", type: "mono" },
    { slot: 4, label: "Max", type: "mono" },
  ],
  fact: [
    { slot: 2, label: "ID", type: "mono" },
    { slot: 3, label: "Min", type: "mono" },
    { slot: 4, label: "Max", type: "mono" },
  ],
  tool: [
    { slot: 2, label: "Name", type: "mono" },
    { slot: 3, label: "Command", type: "mono" },
    { slot: 4, label: "Description", type: "text" },
  ],
  upstream: [
    { slot: 2, label: "ID", type: "mono" },
    { slot: 3, label: "Target", type: "mono" },
    { slot: 4, label: "Description", type: "text" },
  ],
};

/**
 * Derive editable field specs for any tuple row (falls back to Raw JSON when nested arrays/objects exist).
 * @param {unknown[]} tuple
 * @returns {{ specs: FieldSpec[], startRaw: boolean }}
 */
function resolveSchema(tuple) {
  const kind = typeof tuple[1] === "string" ? tuple[1] : "";
  const known = KIND_SCHEMAS[kind];
  if (known) {
    const hasNested = known.some((f) => {
      const v = tuple[f.slot];
      return v !== undefined && v !== null && typeof v === "object";
    });
    return { specs: known, startRaw: hasNested };
  }
  /** @type {FieldSpec[]} */
  const fallback = [];
  let hasNested = false;
  for (let i = 2; i < tuple.length; i++) {
    const v = tuple[i];
    if (v !== null && typeof v === "object") hasNested = true;
    fallback.push({ slot: i, label: `Field ${i}`, type: "mono" });
  }
  return { specs: fallback, startRaw: hasNested || fallback.length === 0 };
}

/**
 * Coerce a string back to an array, number, or boolean matching the original slot value.
 * @param {string} raw
 * @param {unknown} prev
 * @returns {unknown}
 */
function coerceSlot(raw, prev) {
  if (Array.isArray(prev)) {
    const trimmed = raw.trim();
    if (trimmed.startsWith("[")) {
      try {
        const arr = JSON.parse(trimmed);
        if (Array.isArray(arr)) return arr.map((item) => String(item));
      } catch {}
    }
    return trimmed
      ? trimmed
          .split(/\s*,\s*|\s+/)
          .map((part) => part.trim())
          .filter(Boolean)
      : [];
  }
  if (typeof prev === "number" && raw.trim() !== "" && !Number.isNaN(Number(raw))) {
    return Number(raw);
  }
  if (typeof prev === "boolean" && (raw === "true" || raw === "false")) {
    return raw === "true";
  }
  return raw;
}

/**
 * Check whether an inline row editor form currently has un-staged edits.
 * @param {ParentNode | null | undefined} root
 * @returns {boolean}
 */
export function hasUnsavedRowEdit(root) {
  const form =
    root instanceof Element && root.matches("form[data-row-edit]")
      ? root
      : root?.querySelector?.("form[data-row-edit]");
  if (!(form instanceof HTMLFormElement)) return false;
  const rawEl = form.querySelector('textarea[name="raw"]');
  if (rawEl instanceof HTMLTextAreaElement) {
    const initRaw = rawEl.dataset.initialRaw ?? "";
    if (rawEl.value !== initRaw) return true;
  }
  const errEl = form.querySelector('[data-ref="error"]');
  return errEl instanceof HTMLElement && !errEl.hidden && Boolean(errEl.textContent?.trim());
}

/**
 * Build an inline scoped-row editor form cloned from `#c-row-edit`.
 * @param {{
 *   line: number,
 *   rawJsonl: string,
 *   onStage: (line: number, nextJsonl: string) => void,
 *   onCancel: () => void,
 * }} opts
 */
export function buildRowEditor({ line, rawJsonl, onStage, onCancel }) {
  /** @type {unknown[]} */
  let initialTuple = [];
  let parseFailed = false;
  try {
    const parsed = JSON.parse(rawJsonl);
    if (Array.isArray(parsed)) initialTuple = parsed;
    else parseFailed = true;
  } catch {
    parseFailed = true;
  }

  const { specs, startRaw } = resolveSchema(initialTuple);
  const draft = signal(initialTuple.slice());
  const rawMode = signal(parseFailed || startRaw);
  const rawText = signal(rawJsonl);
  const errorMsg = signal("");

  /** @param {number} slot @param {string} nextVal */
  const updateSlot = (slot, nextVal) => {
    const next = draft.get().slice();
    next[slot] = coerceSlot(nextVal, initialTuple[slot]);
    draft.set(next);
    rawText.set(JSON.stringify(next));
    errorMsg.set("");
  };

  /** @returns {unknown[] | null} */
  const parseRawOrError = () => {
    const raw = rawText.get();
    if (NEWLINE_RE.test(raw)) {
      errorMsg.set("JSONL row must be a single line (newlines are not allowed).");
      return null;
    }
    try {
      const parsed = JSON.parse(raw);
      if (!Array.isArray(parsed) || parsed.length < 2) {
        errorMsg.set("Row must be a JSON array with at least [toggle, kind].");
        return null;
      }
      errorMsg.set("");
      return parsed;
    } catch (err) {
      errorMsg.set(err instanceof Error ? err.message : "Invalid JSON array.");
      return null;
    }
  };

  const toggleRaw = () => {
    if (rawMode.get()) {
      const parsed = parseRawOrError();
      if (!parsed) return;
      draft.set(parsed);
      rawMode.set(false);
    } else {
      rawText.set(JSON.stringify(draft.get()));
      errorMsg.set("");
      rawMode.set(true);
    }
  };

  /** @param {Event} e */
  /** @param {Event} e */
  const handleSubmit = (e) => {
    e.preventDefault();
    if (rawMode.get()) {
      const parsed = parseRawOrError();
      if (!parsed) return;
      onStage(line, JSON.stringify(parsed));
      return;
    }
    onStage(line, JSON.stringify(draft.get()));
  };

  const fieldNodes = specs.map((spec) => {
    const val = signal.derived([draft], () => {
      const v = draft.get()[spec.slot];
      return v === undefined || v === null ? "" : String(v);
    });

    if (spec.type === "select" && spec.options) {
      const opts = spec.options.map((opt) => h("#c-edit-opt", null, { opt: { value: opt, text: opt } }));
      return h("#c-edit-select", null, {
        label: spec.label,
        select: {
          "data-slot": String(spec.slot),
          children: opts,
          value: val,
          on: {
            change: (/** @type {Event} */ e) => {
              if (e.target instanceof HTMLSelectElement) updateSlot(spec.slot, e.target.value);
            },
          },
        },
      });
    }

    return h("#c-edit-field", null, {
      label: spec.label,
      input: {
        "data-slot": String(spec.slot),
        "data-mono": spec.type === "mono" ? "true" : "false",
        value: val,
        on: {
          input: (/** @type {Event} */ e) => {
            if (e.target instanceof HTMLInputElement) updateSlot(spec.slot, e.target.value);
          },
        },
      },
    });
  });
  const formNode = h("#c-row-edit", null, {
    form: {
      on: {
        submit: handleSubmit,
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onCancel();
          } else if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
            e.preventDefault();
            handleSubmit(e);
          }
        },
      },
    },
    fields: {
      hidden: rawMode,
      children: fieldNodes,
    },
    "raw-wrap": {
      hidden: signal.derived([rawMode], () => !rawMode.get()),
    },
    "raw-hl": signal.derived([rawText], () => [highlightJson(rawText.get())]),
    raw: {
      "data-initial-raw": rawJsonl,
      value: rawText,
      on: {
        input: (/** @type {Event} */ e) => {
          if (!(e.target instanceof HTMLTextAreaElement)) return;
          const val = e.target.value;
          rawText.set(val);
          errorMsg.set(NEWLINE_RE.test(val) ? "JSONL row must be a single line (newlines are not allowed)." : "");
        },
        scroll: (/** @type {Event} */ e) => {
          if (!(e.target instanceof HTMLTextAreaElement)) return;
          const hl = e.target.previousElementSibling;
          if (hl instanceof HTMLElement) hl.scrollTop = e.target.scrollTop;
        },
      },
    },
    error: {
      hidden: signal.derived([errorMsg], () => errorMsg.get() === ""),
      text: errorMsg,
    },
    "raw-toggle": {
      "aria-pressed": signal.derived([rawMode], () => (rawMode.get() ? "true" : "false")),
      on: { click: toggleRaw },
    },
    cancel: {
      on: { click: onCancel },
    },
  });

  const formEl = formNode.querySelector("form[data-row-edit]");
  if (formEl instanceof HTMLFormElement) {
    formEl.addEventListener(
      "keydown",
      (/** @type {KeyboardEvent} */ e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onCancel();
        }
      },
      { capture: true },
    );
  }
  return formNode;
}
