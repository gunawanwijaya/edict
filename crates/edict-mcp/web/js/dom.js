// @ts-check

/**
 * @template T
 * @typedef {{ get: () => T, set: (next: T) => void, sub: (fn: (v: T) => void) => () => void, [SIGNAL]: true }} Signal
 */

/**
 * @typedef {Record<string, unknown>} Props
 * @typedef {Node | Node[] | Signal<unknown> | Props | string | number | boolean | null | undefined} SlotVal
 */

export const SIGNAL = Symbol("signal");

/**
 * @template T
 * @param {T} initial
 * @returns {Signal<T>}
 */
export function signal(initial) {
  /** @type {T} */
  let value = initial;
  /** @type {Set<(v: T) => void>} */
  const subs = new Set();
  return {
    [SIGNAL]: true,
    get: () => value,
    set(next) {
      if (Object.is(value, next)) return;
      value = next;
      for (const fn of subs) fn(value);
    },
    sub(fn) {
      subs.add(fn);
      return () => subs.delete(fn);
    },
  };
}

/**
 * @template T
 * @param {Signal<any>[]} sources
 * @param {() => T} compute
 * @returns {Signal<T>}
 */
signal.derived = (sources, compute) => {
  const out = signal(compute());
  for (const s of sources) s.sub(() => out.set(compute()));
  return out;
};

/** @param {unknown} v @returns {v is Signal<any>} */
export const isSignal = (v) => Boolean(v && typeof v === "object" && SIGNAL in v);

/** @param {string} s */
const toCamel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());

/** @param {string} s */
const toAriaProp = (s) => `aria${s.slice(5).replace(/(^|-)([a-z])/g, (_, __, c) => c.toUpperCase())}`;

/** @param {string} url */
export async function loadTemplates(url = "/templates.html") {
  const defs = document.getElementById("definitions");
  if (!defs || defs.childElementCount > 0) return;
  const res = await fetch(url);
  if (!res.ok) throw new Error(`Failed to load ${url}: HTTP ${res.status}`);
  const doc = new DOMParser().parseFromString(await res.text(), "text/html");
  defs.replaceChildren(...doc.head.querySelectorAll("template"), ...doc.body.childNodes);
}

/**
 * @param {HTMLElement} el
 * @param {string} key
 * @param {unknown} val
 */
function applyProp(el, key, val) {
  if (key === "on" && val && typeof val === "object") {
    for (const [ev, fn] of Object.entries(val)) {
      if (typeof fn === "function") el.addEventListener(ev, /** @type {EventListener} */ (fn));
    }
    return;
  }
  if (key === "children") {
    mountContent(el, val);
    return;
  }
  /** @param {unknown} v */
  const write = (v) => {
    if (key.startsWith("data-")) {
      const k = toCamel(key.slice(5));
      if (v === null || v === undefined || v === false) delete el.dataset[k];
      else el.dataset[k] = v === true ? "" : String(v);
    } else if (key.startsWith("aria-")) {
      /** @type {any} */ (el)[toAriaProp(key)] = v === null || v === undefined ? null : String(v);
    } else if (key === "tabindex") {
      el.tabIndex = Number(v);
    } else if (key === "text") {
      el.textContent = v === null || v === undefined ? "" : String(v);
    } else if (key === "hidden") {
      el.hidden = Boolean(v);
    } else if (key === "disabled" && "disabled" in el) {
      /** @type {HTMLButtonElement} */ (el).disabled = Boolean(v);
    } else if (key === "value" && "value" in el) {
      const next = v === null || v === undefined ? "" : String(v);
      if (/** @type {HTMLInputElement} */ (el).value !== next) /** @type {HTMLInputElement} */ (el).value = next;
    } else if (key in el) {
      /** @type {any} */ (el)[key] = v;
    }
  };
  if (isSignal(val)) {
    write(val.get());
    val.sub(write);
  } else write(val);
}

/**
 * @param {HTMLElement} el
 * @param {unknown} content
 */
export function mountContent(el, content) {
  /** @param {unknown} v */
  const render = (v) => {
    if (v === null || v === undefined || v === false) el.replaceChildren();
    else if (v instanceof Node) el.replaceChildren(v);
    else if (Array.isArray(v)) el.replaceChildren(...v.filter((n) => n instanceof Node));
    else el.textContent = String(v);
  };
  if (isSignal(content)) {
    render(content.get());
    content.sub(render);
  } else render(content);
}

/**
 * @param {string} selector
 * @param {Props | null} [props]
 * @param {Record<string, SlotVal> | Node[] | null} [slots]
 * @param {Set<string>} [stack]
 * @returns {DocumentFragment}
 */
export function h(selector, props = null, slots = null, stack = new Set()) {
  if (!selector.startsWith("#")) {
    for (const el of document.querySelectorAll(selector)) {
      if (!(el instanceof HTMLElement)) continue;
      if (props) for (const [k, v] of Object.entries(props)) applyProp(el, k, v);
      if (Array.isArray(slots)) mountContent(el, slots);
    }
    return document.createDocumentFragment();
  }
  const id = selector.slice(1);
  if (stack.has(id)) {
    console.warn(`[h] Cyclic template mount rejected: ${[...stack, id].join(" -> ")}`);
    return document.createDocumentFragment();
  }
  const tpl = document.getElementById(id);
  if (!(tpl instanceof HTMLTemplateElement)) {
    console.warn(`[h] Missing template #${id}`);
    return document.createDocumentFragment();
  }
  const nextStack = new Set(stack).add(id);
  const frag = /** @type {DocumentFragment} */ (tpl.content.cloneNode(true));
  const firstEl = frag.firstElementChild instanceof HTMLElement ? frag.firstElementChild : null;
  if (props && firstEl) for (const [k, v] of Object.entries(props)) applyProp(firstEl, k, v);
  if (Array.isArray(slots)) {
    if (firstEl) mountContent(firstEl, slots);
    return frag;
  }
  const slotMap = slots || {};
  for (const el of frag.querySelectorAll("[data-template]")) {
    if (!(el instanceof HTMLElement) || !el.dataset.template) continue;
    const explicit = slotMap[el.dataset.template];
    if (explicit === undefined) el.replaceChildren(h(`#${el.dataset.template}`, null, null, nextStack));
    else if (explicit instanceof Node || Array.isArray(explicit) || isSignal(explicit)) mountContent(el, explicit);
  }
  for (const el of frag.querySelectorAll("[data-ref]")) {
    if (!(el instanceof HTMLElement) || !el.dataset.ref || !(el.dataset.ref in slotMap)) continue;
    const spec = slotMap[el.dataset.ref];
    if (spec === undefined) continue;
    if (spec instanceof Node || Array.isArray(spec) || isSignal(spec) || typeof spec !== "object" || spec === null) {
      mountContent(el, spec);
    } else for (const [k, v] of Object.entries(spec)) applyProp(el, k, v);
  }
  return frag;
}
