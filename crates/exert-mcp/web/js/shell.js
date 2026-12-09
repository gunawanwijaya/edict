// @ts-check

import { h, signal } from "./dom.js";
import { buildSim } from "./sim.js";
import { stageAllPresets, stageComposerSubmit, state, THEME_ORDER } from "./state.js";
import { buildOverview } from "./views.js";

/**
 * @param {{
 *   onSave: () => void,
 *   onReload: () => void,
 *   onSimSubmit: (e: SubmitEvent) => void,
 *   onSelectTool: (name: string) => void,
 * }} handlers
 */
export function buildShell(handlers) {
  const s = state;
  const isLight = signal.derived([s.theme], () => s.theme.get() === "light");
  const isAuto = signal.derived([s.theme], () => s.theme.get() === "auto");
  const isDark = signal.derived([s.theme], () => s.theme.get() === "dark");
  const isOverview = signal.derived([s.tab], () => s.tab.get() === "overview");
  const isSim = signal.derived([s.tab], () => s.tab.get() === "sim");
  const showTop = signal(false);
  window.addEventListener("scroll", () => showTop.set(window.scrollY > 320), { passive: true });

  return h("#v-shell", null, {
    project: signal.derived([s.meta], () => s.meta.get().project || "exert"),
    "canon-file": signal.derived([s.exert], () => s.exert.get().root_file || ".exert-mcp.jsonl"),
    dirty: {
      hidden: signal.derived([s.meta], () => !s.meta.get().dirty),
    },
    mode: {
      text: signal.derived([s.meta], () => `mcp: ${s.meta.get().mode}`),
      "data-state": signal.derived([s.meta], () => (s.meta.get().mcp_http ? "ok" : "off")),
    },
    "cvd-toggle": {
      "aria-checked": s.cvd,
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
      hidden: signal.derived([s.exert], () => !s.exert.get().uninitialized),
    },
    "seed-desc": signal.derived(
      [s.exert],
      () =>
        `Detected stacks: ${(s.exert.get().detected_stacks || ["generic"]).join(", ")}. Stage disabled presets or run exert_seed_guide from your AI client.`,
    ),
    "seed-stage": { on: { click: stageAllPresets } },
    composer: {
      hidden: signal.derived([s.composer], () => !s.composer.get().open || s.composer.get().mode === "replace"),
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
    "comp-cancel": {
      on: { click: () => s.composer.set({ ...s.composer.get(), open: false }) },
    },
    "v-overview": buildOverview(handlers.onSave),
    "v-sim": buildSim(handlers.onSimSubmit, handlers.onSelectTool),
    "panel-overview": { hidden: isSim },
    "panel-sim": { hidden: isOverview },
    "scroll-top": {
      hidden: signal.derived([showTop], () => !showTop.get()),
      on: { click: () => window.scrollTo({ top: 0, behavior: "smooth" }) },
    },
    "colophon-ver": signal.derived([s.meta], () => {
      const m = s.meta.get();
      const v = m.version ? `v${m.version}` : "v0.4";
      return m.git_sha ? `${v} (${m.git_sha})` : v;
    }),
    "colophon-meta": signal.derived([s.meta, s.exert], () => {
      const m = s.meta.get();
      const d = s.exert.get();
      const parts = [`vcs: ${m.vcs}`, d.schema || "builtin:v0"];
      if (d.fingerprint) parts.push(`fp:${d.fingerprint.slice(0, 8)}`);
      return parts.join(" · ");
    }),
  });
}
