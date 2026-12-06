// @ts-check

import { h } from "./dom.js";

/**
 * @typedef {{ source: string, line: number, orig: number, next: number, raw: string }} StagedEdit
 */

const DIFF_CHARS_MAX = 120;

/** @param {string} raw @param {number} next */
export function previewFlip(raw, next) {
  return raw.replace(/^\[\s*[01]/, `[${next}`);
}

/**
 * Isolate the exact mutated character span (common prefix + common suffix).
 * @param {string} before
 * @param {string} after
 */
export function splitDiff(before, after) {
  let p = 0;
  const minLen = Math.min(before.length, after.length);
  while (p < minLen && before.charCodeAt(p) === after.charCodeAt(p)) p++;
  let s = 0;
  while (
    s < minLen - p &&
    before.charCodeAt(before.length - 1 - s) === after.charCodeAt(after.length - 1 - s)
  ) {
    s++;
  }
  return {
    pre: before.slice(0, p),
    oldMid: before.slice(p, before.length - s),
    nextMid: after.slice(p, after.length - s),
    post: before.slice(before.length - s),
  };
}

/**
 * Count ONLY mutated diff characters (oldMid.length + nextMid.length):
 * - <= 120 diff chars: full single-line JSONL row `:3 [10,"law","sec/..."`
 * - > 120 diff chars: 2-line `-` / `+` block
 * @param {StagedEdit} edit
 * @param {boolean} multiFile
 */
export function renderDiffHunk(edit, multiFile) {
  const after = previewFlip(edit.raw, edit.next);
  const { pre, oldMid, nextMid, post } = splitDiff(edit.raw, after);
  const diffLen = oldMid.length + nextMid.length;
  const loc = multiFile || edit.source !== "data.jsonl" ? `${edit.source}:${edit.line}` : `:${edit.line}`;

  if (diffLen <= DIFF_CHARS_MAX) {
    return h("#diff-inline", null, {
      loc,
      pre,
      old: oldMid,
      next: nextMid,
      post,
    });
  }

  return h("#diff-block", null, {
    loc: `${edit.source}:${edit.line}`,
    "pre-old": pre,
    old: oldMid,
    "post-old": post,
    "pre-next": pre,
    next: nextMid,
    "post-next": post,
  });
}
