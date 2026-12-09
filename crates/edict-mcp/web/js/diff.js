// @ts-check

import { h } from "./dom.js";

/**
 * @typedef {{ key: string, op: "toggle" | "replace" | "insert" | "delete", source: string, line: number, insertLine?: number, orig?: number, next?: number, raw: string, nextRaw?: string }} StagedEdit
 */

const DIFF_CHARS_MAX = 120;

/** @param {string} raw @param {number} next */
export function previewFlip(raw, next) {
  return raw.replace(/^\[\s*[01]/, `[${next}`);
}

/**
 * @param {string} before
 * @param {string} after
 */
export function splitDiff(before, after) {
  let p = 0;
  const minLen = Math.min(before.length, after.length);
  while (p < minLen && before.charCodeAt(p) === after.charCodeAt(p)) p++;
  let s = 0;
  while (s < minLen - p && before.charCodeAt(before.length - 1 - s) === after.charCodeAt(after.length - 1 - s)) s++;
  return {
    pre: before.slice(0, p),
    oldMid: before.slice(p, before.length - s),
    nextMid: after.slice(p, after.length - s),
    post: before.slice(before.length - s),
  };
}

/**
 * @param {StagedEdit} edit
 * @param {boolean} multiFile
 */
export function renderDiffHunk(edit, multiFile) {
  if (edit.op === "insert") {
    return h("#c-diff-inline", null, {
      loc: edit.insertLine ? `+:${edit.insertLine}` : "+new",
      pre: "",
      old: "",
      next: edit.nextRaw || edit.raw,
      post: "",
    });
  }
  if (edit.op === "delete") {
    const loc = `${edit.source}:${edit.line}`;
    return h("#c-diff-inline", null, {
      loc,
      pre: "",
      old: edit.raw,
      next: "",
      post: "",
    });
  }
  const after = edit.op === "replace" ? edit.nextRaw || edit.raw : previewFlip(edit.raw, edit.next ?? 0);
  const { pre, oldMid, nextMid, post } = splitDiff(edit.raw, after);
  const diffLen = oldMid.length + nextMid.length;
  const loc = multiFile ? `${edit.source}:${edit.line}` : `:${edit.line}`;

  if (diffLen <= DIFF_CHARS_MAX) {
    return h("#c-diff-inline", null, {
      loc,
      pre,
      old: oldMid,
      next: nextMid,
      post,
    });
  }
  return h("#c-diff-block", null, {
    loc: `${edit.source}:${edit.line}`,
    "pre-old": pre,
    old: oldMid,
    "post-old": post,
    "pre-next": pre,
    next: nextMid,
    "post-next": post,
  });
}
