// @ts-check

import { renderDiffHunk } from "./diff.js";
import { h, signal } from "./dom.js";
import { buildSim } from "./sim.js";
import { discardStaged, stageAllPresets, stageComposerSubmit, state, THEME_ORDER } from "./state.js";
import { buildOverview } from "./views.js";

const ROW_TEMPLATES = {
  law: '[0,"law","domain/rule-id","gate","^src/.*","^$","TODO","Short title","How to remediate"]',
  gate: '[0,"gate","test-suite",["cargo","test","--quiet"],120]',
  tool: '[0,"tool","my-tool","Describe tool",{"arg":"string"},["echo","{{arg}}"]]',
};

/**
 * @param {{
 *   onSave: () => void,
 *   onReload: () => void,
 *   onSimSubmit: (e: SubmitEvent) => void,
 * }} handlers
 */
export function buildShell(handlers) {
  const s = state;
  const stagedList = signal.derived([s.staged], () =>
    Object.values(s.staged.get()).sort((a, b) => a.source.localeCompare(b.source) || a.line - b.line),
  );
  const isLight = signal.derived([s.theme], () => s.theme.get() === "light");
  const isAuto = signal.derived([s.theme], () => s.theme.get() === "auto");
  const isDark = signal.derived([s.theme], () => s.theme.get() === "dark");
  const isOverview = signal.derived([s.tab], () => s.tab.get() === "overview");
  const isSim = signal.derived([s.tab], () => s.tab.get() === "sim");

  return h("#shell", null, {
    project: signal.derived([s.meta], () => s.meta.get().project || ""),
    "canon-file": signal.derived([s.edict], () => s.edict.get().root_file || ".edict.jsonl"),
    vcs: signal.derived([s.meta], () => `vcs: ${s.meta.get().vcs}`),
    dirty: {
      hidden: signal.derived([s.meta], () => !s.meta.get().dirty),
      "data-state": "warn",
      text: "canon modified",
    },
    mode: {
      text: signal.derived([s.meta], () => `mcp: ${s.meta.get().mode}`),
      "data-state": signal.derived([s.meta], () => (s.meta.get().mcp_http ? "ok" : "off")),
    },
    "cvd-toggle": {
      "aria-pressed": s.cvd,
      "data-active": s.cvd,
      on: { click: () => s.cvd.set(!s.cvd.get()) },
    },
    "theme-group": {
      on: {
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
          e.preventDefault();
          const nextMode = THEME_ORDER[(THEME_ORDER.indexOf(s.theme.get()) + (e.key === "ArrowRight" ? 1 : 2)) % 3];
          s.theme.set(nextMode);
          const btn = document.querySelector(`[data-ref="theme-${nextMode}"]`);
          if (btn instanceof HTMLElement) btn.focus();
        },
      },
    },
    "theme-light": {
      "aria-pressed": isLight,
      "data-active": isLight,
      tabindex: signal.derived([isLight], () => (isLight.get() ? 0 : -1)),
      on: { click: () => s.theme.set("light") },
    },
    "theme-auto": {
      "aria-pressed": isAuto,
      "data-active": isAuto,
      tabindex: signal.derived([isAuto], () => (isAuto.get() ? 0 : -1)),
      on: { click: () => s.theme.set("auto") },
    },
    "theme-dark": {
      "aria-pressed": isDark,
      "data-active": isDark,
      tabindex: signal.derived([isDark], () => (isDark.get() ? 0 : -1)),
      on: { click: () => s.theme.set("dark") },
    },
    "new-row": {
      on: {
        click: () =>
          s.composer.set({
            open: true,
            mode: "insert",
            source: s.edict.get().root_file || ".edict.jsonl",
            line: 0,
            origRaw: "",
            raw: ROW_TEMPLATES.law,
          }),
      },
    },
    reload: { on: { click: handlers.onReload } },
    tablist: {
      on: {
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
            e.preventDefault();
            s.tab.set(s.tab.get() === "overview" ? "sim" : "overview");
          }
        },
      },
    },
    "tab-overview": {
      "aria-selected": isOverview,
      "data-active": isOverview,
      tabindex: signal.derived([isOverview], () => (isOverview.get() ? 0 : -1)),
      on: { click: () => s.tab.set("overview") },
    },
    "tab-sim": {
      "aria-selected": isSim,
      "data-active": isSim,
      tabindex: signal.derived([isSim], () => (isSim.get() ? 0 : -1)),
      on: { click: () => s.tab.set("sim") },
    },
    "seed-banner": {
      hidden: signal.derived([s.edict], () => !s.edict.get().uninitialized),
    },
    "seed-desc": signal.derived(
      [s.edict],
      () =>
        `Detected stacks: ${(s.edict.get().detected_stacks || ["generic"]).join(", ")}. Stage disabled presets or run edict_seed_guide from your AI client.`,
    ),
    "seed-stage": { on: { click: stageAllPresets } },
    composer: {
      hidden: signal.derived([s.composer], () => !s.composer.get().open),
    },
    "comp-title": signal.derived([s.composer], () =>
      s.composer.get().mode === "replace" ? "Edit JSONL Row" : "Stage New JSONL Row",
    ),
    "comp-loc": signal.derived([s.composer], () =>
      s.composer.get().mode === "replace"
        ? `${s.composer.get().source}:${s.composer.get().line}`
        : `append -> ${s.composer.get().source}`,
    ),
    "comp-input": {
      value: signal.derived([s.composer], () => s.composer.get().raw),
      on: {
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLInputElement) s.composer.set({ ...s.composer.get(), raw: e.target.value });
        },
      },
    },
    "comp-form": {
      on: {
        submit: (/** @type {SubmitEvent} */ e) => {
          e.preventDefault();
          stageComposerSubmit(s.composer.get().raw);
        },
      },
    },
    "comp-preset-law": {
      on: { click: () => s.composer.set({ ...s.composer.get(), raw: ROW_TEMPLATES.law }) },
    },
    "comp-preset-gate": {
      on: { click: () => s.composer.set({ ...s.composer.get(), raw: ROW_TEMPLATES.gate }) },
    },
    "comp-preset-tool": {
      on: { click: () => s.composer.set({ ...s.composer.get(), raw: ROW_TEMPLATES.tool }) },
    },
    "comp-cancel": {
      on: { click: () => s.composer.set({ ...s.composer.get(), open: false }) },
    },
    "stage-bar": {
      hidden: signal.derived([stagedList], () => stagedList.get().length === 0),
    },
    "stage-count": signal.derived(
      [stagedList],
      () => `${stagedList.get().length} staged ${stagedList.get().length === 1 ? "change" : "changes"}`,
    ),
    "stage-msg": s.stageNote,
    "stage-discard": { disabled: s.saving, on: { click: discardStaged } },
    "stage-save": { disabled: s.saving, on: { click: handlers.onSave } },
    "stage-save-label": signal.derived([s.edict], () => `Apply to ${s.edict.get().root_file || ".edict.jsonl"}`),
    "stage-diff": signal.derived([stagedList], () =>
      stagedList.get().map((e) => renderDiffHunk(e, new Set(stagedList.get().map((x) => x.source)).size > 1)),
    ),
    overview: buildOverview(),
    sim: buildSim(handlers.onSimSubmit),
    "panel-overview": { hidden: isSim },
    "panel-sim": { hidden: isOverview },
  });
}
