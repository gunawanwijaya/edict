// @ts-check

import { renderDiffHunk } from "./diff.js";
import { h, signal } from "./dom.js";
import { buildRowEditor, hasUnsavedRowEdit } from "./row-edit.js";
import { focusFilter } from "./sim.js";
import {
  discardStaged,
  ROW_TEMPLATES,
  renderSwitch,
  runDryRunStaged,
  SHORTCUT_LABEL,
  stageComposerSubmit,
  stageDeleteRow,
  stageInsertRow,
  state,
} from "./state.js";

/**
 * @param {string} needle
 * @param {(string | number)[]} fields
 */
function matchesQuery(needle, fields) {
  return !needle || fields.some((f) => String(f).toLowerCase().includes(needle));
}

/** @param {import("./api.js").RowCoord} row */
function renderRowOps(row) {
  return h("#c-row-ops", null, {
    edit: {
      disabled: !row.line,
      on: {
        click: () => {
          const cur = state.composer.get();
          const sameRow = cur.open && cur.mode === "replace" && cur.source === row.source && cur.line === row.line;
          if (cur.open && hasUnsavedRowEdit(document)) {
            if (!window.confirm("Discard un-staged inline edits?")) return;
          }
          if (sameRow) {
            state.composer.set({ ...cur, open: false });
            return;
          }
          const st = state.staged.get()[`${row.source}:${row.line}`];
          const curRaw = st?.nextRaw || row.raw;
          state.composer.set({
            open: true,
            mode: "replace",
            source: row.source,
            line: row.line,
            origRaw: row.raw,
            raw: curRaw,
          });
        },
      },
    },
    del: { disabled: !row.line, on: { click: () => stageDeleteRow(row) } },
  });
}

/**
 * Mount the inline row editor inside `li[data-row]` when this row is actively being edited.
 * @param {DocumentFragment} frag
 * @param {import("./api.js").RowCoord} row
 * @param {string} activeKey
 */
function withInlineEditor(frag, row, activeKey) {
  const key = row.line ? `${row.source}:${row.line}` : "";
  if (!key || key !== activeKey) return frag;
  const li = frag.querySelector("li[data-row]");
  if (!(li instanceof HTMLElement)) return frag;
  li.dataset.editing = "";
  const st = state.staged.get()[key];
  const curRaw = st?.nextRaw || row.raw;
  li.append(
    buildRowEditor({
      line: row.line,
      rawJsonl: curRaw,
      onStage: (_line, nextJsonl) => stageComposerSubmit(nextJsonl),
      onCancel: () => state.composer.set({ ...state.composer.get(), open: false }),
    }),
  );
  return frag;
}

/** @param {import("./api.js").RowCoord} r */
const fmtLoc = (r) => (r.line ? `:${r.line}` : ":*");

/** @param {import("./api.js").RowCoord} r */
const fmtSource = (r) => (r.line ? `${r.source}:${r.line}` : "preset");

/**
 * Render a clickable `(+)` edge rail that tracks pointer X and expands an inline row composer.
 * @param {string} defaultKind
 * @param {number} insertLine 0 = append-only (categorized), >= 2 = positional insert (sorted)
 */
function renderEdgeInsert(defaultKind, insertLine) {
  const open = signal(false);
  const kind = signal(defaultKind);
  const raw = signal(ROW_TEMPLATES[defaultKind] || ROW_TEMPLATES.law);
  let touched = false;

  const frag = h("#c-edge-insert", null, {
    "edge-btn": {
      hidden: open,
      "data-edge": insertLine >= 2 ? "insert" : "append",
      "aria-label": insertLine >= 2 ? `Insert row at line ${insertLine}` : `Append ${defaultKind} row`,
      on: {
        pointermove: (/** @type {PointerEvent} */ e) => {
          if (e.currentTarget instanceof HTMLElement) {
            const rect = e.currentTarget.getBoundingClientRect();
            const x = Math.max(14, Math.min(rect.width - 14, e.clientX - rect.left));
            e.currentTarget.style.setProperty("--x", `${Math.round(x)}px`);
          }
        },
        pointerleave: (/** @type {PointerEvent} */ e) => {
          if (e.currentTarget instanceof HTMLElement) e.currentTarget.style.removeProperty("--x");
        },
        click: () => {
          touched = false;
          kind.set(defaultKind);
          raw.set(ROW_TEMPLATES[defaultKind] || ROW_TEMPLATES.law);
          open.set(true);
        },
      },
    },
    "edge-form": {
      hidden: signal.derived([open], () => !open.get()),
      on: {
        submit: (/** @type {SubmitEvent} */ e) => {
          e.preventDefault();
          stageInsertRow(raw.get(), insertLine);
          open.set(false);
        },
      },
    },
    "edge-icon": {
      "data-kind": kind,
    },
    "edge-kind": {
      value: kind,
      on: {
        change: (/** @type {Event} */ e) => {
          if (!(e.target instanceof HTMLSelectElement)) return;
          const next = e.target.value;
          kind.set(next);
          if (!touched) raw.set(ROW_TEMPLATES[next] || ROW_TEMPLATES.law);
          const useEl = e.target.closest("form")?.querySelector('[data-ref="edge-icon-use"]');
          if (useEl && "href" in useEl) {
            /** @type {SVGUseElement} */ (useEl).href.baseVal = `#i-type-${next}`;
          }
        },
      },
    },
    "edge-input": {
      value: raw,
      on: {
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLInputElement) {
            touched = true;
            raw.set(e.target.value);
          }
        },
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            open.set(false);
          }
        },
      },
    },
    "edge-cancel": { on: { click: () => open.set(false) } },
  });

  const useEl = frag.querySelector('[data-ref="edge-icon-use"]');
  if (useEl && "href" in useEl) {
    /** @type {SVGUseElement} */ (useEl).href.baseVal = `#i-type-${defaultKind}`;
  }
  return frag;
}

/** @param {import("./api.js").LawSummary} l @param {string} activeKey */
function renderLawRow(l, activeKey) {
  return withInlineEditor(
    h("#c-law-row", null, {
      loc: fmtLoc(l),
      switch: renderSwitch(l, l.id),
      id: l.id,
      severity: { text: l.severity, "data-state": l.severity === "gate" ? "ok" : "warn" },
      include: l.include,
      title: l.title,
      ops: renderRowOps(l),
    }),
    l,
    activeKey,
  );
}

/** @param {import("./api.js").GateSummary} g @param {string} activeKey */
function renderGateRow(g, activeKey) {
  return withInlineEditor(
    h("#c-gate-row", null, {
      loc: fmtLoc(g),
      switch: renderSwitch(g, g.id),
      "kind-icon": { "data-kind": "gate", title: "Gate", "aria-label": "Gate" },
      kind: { text: "gate", "data-state": "ok" },
      id: g.id,
      detail: `${g.cmd.join(" ")} (${g.timeout_sec}s)`,
      ops: renderRowOps(g),
    }),
    g,
    activeKey,
  );
}

/** @param {import("./api.js").RatchetSummary} r @param {string} activeKey */
function renderRatchetRow(r, activeKey) {
  const frag = h("#c-gate-row", null, {
    loc: fmtLoc(r),
    switch: renderSwitch(r, `${r.kind}:${r.file}`),
    "kind-icon": { "data-kind": "ratchet", title: "Ratchet", "aria-label": "Ratchet" },
    kind: { text: "ratchet", "data-state": "warn" },
    id: r.kind,
    detail: `${r.file} <= ${r.max}`,
    ops: renderRowOps(r),
  });
  const useEl = frag.querySelector('[data-ref="kind-use"]');
  if (useEl && "href" in useEl) /** @type {SVGUseElement} */ (useEl).href.baseVal = "#i-type-ratchet";
  return withInlineEditor(frag, r, activeKey);
}

/** @param {import("./api.js").FactSummary} f @param {string} activeKey */
function renderFactRow(f, activeKey) {
  return withInlineEditor(
    h("#c-fact-row", null, {
      loc: fmtLoc(f),
      switch: renderSwitch(f, f.id),
      id: f.id,
      bounds: `${f.min} .. ${f.max}`,
      ops: renderRowOps(f),
    }),
    f,
    activeKey,
  );
}

/** @param {import("./api.js").ToolSummary} t @param {string} activeKey */
function renderToolRow(t, activeKey) {
  return withInlineEditor(
    h("#c-tool-row", null, {
      loc: fmtLoc(t),
      switch: renderSwitch(t, t.name),
      name: t.name,
      desc: t.description,
      ops: renderRowOps(t),
    }),
    t,
    activeKey,
  );
}

/** @param {import("./api.js").UpstreamSummary} u @param {string} activeKey */
function renderUpstreamRow(u, activeKey) {
  const tier = u.status?.conformance || "unknown";
  const pv = u.status?.protocol_version ? ` (${u.status.protocol_version})` : "";
  const st =
    u.status?.state === "error"
      ? "error"
      : tier === "modern" || tier === "current"
        ? "ok"
        : tier === "legacy"
          ? "warn"
          : "idle";
  return withInlineEditor(
    h("#c-upstream-row", null, {
      loc: fmtLoc(u),
      switch: renderSwitch(u, u.id),
      id: u.id,
      conf: { text: `${u.status?.state || "idle"} · ${tier}${pv}`, "data-state": st },
      allow: u.allow.join(", "),
      ops: renderRowOps(u),
    }),
    u,
    activeKey,
  );
}

/** @param {import("./api.js").DecisionSummary} d @param {string} activeKey */
function renderDecisionRow(d, activeKey) {
  return withInlineEditor(
    h("#c-decision-row", null, {
      loc: fmtLoc(d),
      switch: renderSwitch(d, `decision #${d.seq}`),
      summary: d.summary,
      seq: `#${d.seq}`,
      ts: d.ts,
      reason: d.reason,
      ops: renderRowOps(d),
    }),
    d,
    activeKey,
  );
}

/** @param {() => void} onSave */
export function buildOverview(onSave) {
  const s = state;
  const editingKey = signal.derived([s.composer], () => {
    const c = s.composer.get();
    return c.open && c.mode === "replace" ? `${c.source}:${c.line}` : "";
  });
  const stagedList = signal.derived([s.staged], () =>
    Object.values(s.staged.get()).sort((a, b) => a.source.localeCompare(b.source) || a.line - b.line),
  );
  const dryRunRunning = signal.derived([s.stageDryRun], () => s.stageDryRun.get().running);
  const dryRunHidden = signal.derived(
    [s.stageDryRun],
    () => !s.stageDryRun.get().status && !s.stageDryRun.get().detail,
  );
  const filterFocused = signal(false);
  const isSorted = signal.derived([s.viewMode], () => s.viewMode.get() === "sorted");
  const isCat = signal.derived([s.viewMode], () => s.viewMode.get() === "categorized");
  const needle = signal.derived([s.query], () => s.query.get().trim().toLowerCase());
  const hasQuery = signal.derived([needle], () => needle.get().length > 0);

  const laws = signal.derived([s.edict, needle], () =>
    (s.edict.get().laws || []).filter((l) =>
      matchesQuery(needle.get(), [l.id, l.severity, l.include, l.title, fmtSource(l)]),
    ),
  );
  const gates = signal.derived([s.edict, needle], () =>
    (s.edict.get().gates || []).filter((g) =>
      matchesQuery(needle.get(), ["gate", g.id, g.cmd.join(" "), fmtSource(g)]),
    ),
  );
  const ratchets = signal.derived([s.edict, needle], () =>
    (s.edict.get().ratchets || []).filter((r) =>
      matchesQuery(needle.get(), ["ratchet", r.kind, r.file, r.max, fmtSource(r)]),
    ),
  );
  const facts = signal.derived([s.edict, needle], () =>
    (s.edict.get().facts || []).filter((f) => matchesQuery(needle.get(), ["fact", f.id, f.min, f.max, fmtSource(f)])),
  );
  const tools = signal.derived([s.edict, needle], () =>
    (s.edict.get().tools || []).filter((t) => matchesQuery(needle.get(), [t.name, t.description, fmtSource(t)])),
  );
  const upstreams = signal.derived([s.edict, needle], () =>
    (s.edict.get().upstreams || []).filter((u) =>
      matchesQuery(needle.get(), [u.id, u.description, u.status?.conformance || "", fmtSource(u)]),
    ),
  );
  const decisions = signal.derived([s.edict, needle], () =>
    (s.edict.get().decisions || []).filter((d) => matchesQuery(needle.get(), [`#${d.seq}`, d.summary, d.reason, d.ts])),
  );
  const total = signal.derived(
    [laws, gates, ratchets, facts, tools, upstreams, decisions],
    () =>
      laws.get().length +
      gates.get().length +
      ratchets.get().length +
      facts.get().length +
      tools.get().length +
      upstreams.get().length +
      decisions.get().length,
  );

  /** @param {Node[]} nodes @param {string} appendKind */
  const withEdges = (nodes, appendKind) => [...nodes, renderEdgeInsert(appendKind, 0)];

  const sortedNodes = signal.derived([laws, gates, ratchets, facts, tools, upstreams, decisions, editingKey], () => {
    const active = editingKey.get();
    /** @type {Array<{ line: number, kind: string, render: () => DocumentFragment }>} */
    const entries = [
      ...laws.get().map((r) => ({ line: r.line, kind: "law", render: () => renderLawRow(r, active) })),
      ...gates.get().map((r) => ({ line: r.line, kind: "gate", render: () => renderGateRow(r, active) })),
      ...ratchets.get().map((r) => ({ line: r.line, kind: "ratchet", render: () => renderRatchetRow(r, active) })),
      ...facts.get().map((r) => ({ line: r.line, kind: "fact", render: () => renderFactRow(r, active) })),
      ...tools.get().map((r) => ({ line: r.line, kind: "tool", render: () => renderToolRow(r, active) })),
      ...upstreams.get().map((r) => ({ line: r.line, kind: "upstream", render: () => renderUpstreamRow(r, active) })),
      ...decisions.get().map((r) => ({ line: r.line, kind: "decision", render: () => renderDecisionRow(r, active) })),
    ].sort((a, b) => a.line - b.line);

    /** @type {Node[]} */
    const out = [renderEdgeInsert(entries[0]?.kind || "law", 2)];
    for (const item of entries) {
      out.push(item.render());
      out.push(renderEdgeInsert(item.kind, item.line > 0 ? item.line + 1 : 0));
    }
    return out;
  });

  return h("#v-overview", null, {
    "stat-lines": signal.derived([s.edict], () => String(s.edict.get().raw_lines || 0)),
    "stat-laws": signal.derived([s.edict], () =>
      String((s.edict.get().laws || []).filter((l) => l.toggle !== 0).length),
    ),
    "stat-gates": signal.derived([s.edict], () =>
      String(
        (s.edict.get().gates || []).filter((g) => g.toggle !== 0).length +
          (s.edict.get().ratchets || []).filter((r) => r.toggle !== 0).length,
      ),
    ),
    "stat-facts": signal.derived([s.edict], () =>
      String((s.edict.get().facts || []).filter((f) => f.toggle !== 0).length),
    ),
    "stat-tools": signal.derived([s.edict], () =>
      String((s.edict.get().tools || []).filter((t) => t.toggle !== 0).length),
    ),
    "stat-upstreams": signal.derived([s.edict], () =>
      String((s.edict.get().upstreams || []).filter((u) => u.toggle !== 0).length),
    ),
    "view-categorized": {
      "aria-pressed": isCat,
      "data-active": isCat,
      on: { click: () => s.viewMode.set("categorized") },
    },
    "view-sorted": {
      "aria-pressed": isSorted,
      "data-active": isSorted,
      on: { click: () => s.viewMode.set("sorted") },
    },
    "filter-input": {
      value: s.query,
      on: {
        focus: () => filterFocused.set(true),
        blur: () => filterFocused.set(false),
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLInputElement) s.query.set(e.target.value);
        },
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            if (s.query.get()) s.query.set("");
            else if (e.target instanceof HTMLInputElement) e.target.blur();
          }
        },
      },
    },
    "filter-count": {
      hidden: signal.derived([hasQuery], () => !hasQuery.get()),
      "data-state": signal.derived([total], () => (total.get() > 0 ? "ok" : "warn")),
      text: signal.derived([total], () => `${total.get()} ${total.get() === 1 ? "match" : "matches"}`),
    },
    "filter-kbd": {
      text: signal.derived([hasQuery, filterFocused], () =>
        hasQuery.get() || filterFocused.get() ? "Esc" : SHORTCUT_LABEL,
      ),
      on: {
        mousedown: (/** @type {MouseEvent} */ e) => e.preventDefault(),
        click: () => {
          if (hasQuery.get()) s.query.set("");
          else if (filterFocused.get()) {
            const inp = document.querySelector('[data-ref="filter-input"]');
            if (inp instanceof HTMLElement) inp.blur();
          } else {
            focusFilter();
          }
        },
      },
    },
    "stage-bar": {
      hidden: signal.derived([stagedList], () => stagedList.get().length === 0),
    },
    "stage-count": signal.derived(
      [stagedList],
      () => `${stagedList.get().length} staged ${stagedList.get().length === 1 ? "change" : "changes"}`,
    ),
    "stage-msg": s.stageNote,
    "stage-dry-run": {
      disabled: signal.derived([s.saving, dryRunRunning], () => Boolean(s.saving.get()) || dryRunRunning.get()),
      on: { click: runDryRunStaged },
    },
    "stage-dry-run-label": signal.derived([dryRunRunning], () =>
      dryRunRunning.get() ? "Dry-Running..." : "Dry-Run Staged",
    ),
    "stage-dryrun-result": {
      hidden: dryRunHidden,
      "data-state": signal.derived([s.stageDryRun], () => s.stageDryRun.get().state),
    },
    "stage-dryrun-badge": {
      text: signal.derived([s.stageDryRun], () => s.stageDryRun.get().badge),
      "data-state": signal.derived([s.stageDryRun], () => s.stageDryRun.get().state),
    },
    "stage-dryrun-status": signal.derived([s.stageDryRun], () => s.stageDryRun.get().status),
    "stage-dryrun-summary": signal.derived([s.stageDryRun], () => s.stageDryRun.get().summary),
    "stage-dryrun-body": signal.derived([s.stageDryRun], () => s.stageDryRun.get().detail),
    "stage-discard": { disabled: s.saving, on: { click: discardStaged } },
    "stage-save": { disabled: s.saving, on: { click: onSave } },
    "stage-save-label": signal.derived([s.edict], () => `Apply to ${s.edict.get().root_file || ".edict-mcp.jsonl"}`),
    "stage-diff": signal.derived([stagedList], () =>
      stagedList.get().map((e) => renderDiffHunk(e, new Set(stagedList.get().map((x) => x.source)).size > 1)),
    ),
    "filter-empty": {
      hidden: signal.derived([hasQuery, total], () => !hasQuery.get() || total.get() > 0),
    },
    "filter-empty-msg": signal.derived([s.query], () => `No governance rows match "${s.query.get().trim()}".`),
    "card-sorted": {
      hidden: signal.derived([isSorted, total], () => !isSorted.get() || total.get() === 0),
    },
    "list-sorted": sortedNodes,
    "card-laws": {
      hidden: signal.derived(
        [isSorted, hasQuery, laws],
        () => isSorted.get() || (hasQuery.get() && laws.get().length === 0),
      ),
    },
    "tbody-laws": signal.derived([laws, editingKey], () =>
      withEdges(
        laws.get().map((l) => renderLawRow(l, editingKey.get())),
        "law",
      ),
    ),
    "card-gates": {
      hidden: signal.derived(
        [isSorted, hasQuery, gates, ratchets],
        () => isSorted.get() || (hasQuery.get() && gates.get().length + ratchets.get().length === 0),
      ),
    },
    "tbody-gates": signal.derived([gates, ratchets, editingKey], () => {
      const active = editingKey.get();
      return withEdges(
        [
          ...gates.get().map((g) => renderGateRow(g, active)),
          ...ratchets.get().map((r) => renderRatchetRow(r, active)),
        ],
        "gate",
      );
    }),
    "card-facts": {
      hidden: signal.derived([isSorted, facts], () => isSorted.get() || facts.get().length === 0),
    },
    "tbody-facts": signal.derived([facts, editingKey], () =>
      withEdges(
        facts.get().map((f) => renderFactRow(f, editingKey.get())),
        "fact",
      ),
    ),
    "card-tools": {
      hidden: signal.derived(
        [isSorted, hasQuery, tools],
        () => isSorted.get() || (hasQuery.get() && tools.get().length === 0),
      ),
    },
    "tbody-tools": signal.derived([tools, editingKey], () =>
      withEdges(
        tools.get().map((t) => renderToolRow(t, editingKey.get())),
        "tool",
      ),
    ),
    "card-upstreams": {
      hidden: signal.derived([isSorted, upstreams], () => isSorted.get() || upstreams.get().length === 0),
    },
    "tbody-upstreams": signal.derived([upstreams, editingKey], () =>
      withEdges(
        upstreams.get().map((u) => renderUpstreamRow(u, editingKey.get())),
        "upstream",
      ),
    ),
    "card-decisions": {
      hidden: signal.derived([isSorted, decisions], () => isSorted.get() || decisions.get().length === 0),
    },
    "tbody-decisions": signal.derived([decisions, editingKey], () =>
      withEdges(
        decisions.get().map((d) => renderDecisionRow(d, editingKey.get())),
        "decision",
      ),
    ),
  });
}
