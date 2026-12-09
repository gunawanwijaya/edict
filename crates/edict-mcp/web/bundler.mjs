// @ts-check

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, resolve } from "node:path";

const webDir = import.meta.dirname;
const crateDir = dirname(webDir);
const repoRoot = resolve(crateDir, "../..");
const esbuild = process.env.ESBUILD_BIN || resolve(repoRoot, ".cache/bin/esbuild");
const tplDir = resolve(webDir, "templates");

function stitchTemplates() {
  const parts = [];
  const iconsPath = resolve(tplDir, "icons.svg");
  parts.push(readFileSync(iconsPath, "utf8").trim());

  const files = readdirSync(tplDir)
    .filter((f) => f.endsWith(".html"))
    .sort();

  let mismatch = false;
  for (const file of files) {
    const stem = basename(file, ".html");
    const content = readFileSync(resolve(tplDir, file), "utf8").trim();
    const match = content.match(/^<template\s+id="([^"]+)">/);
    if (!match || match[1] !== stem || !/^(?:v|c|a)-/.test(stem)) {
      console.error(`[ui] template id mismatch: ${file} has id="${match?.[1] ?? "missing"}" (expected "${stem}")`);
      mismatch = true;
    }
    parts.push(content);
  }
  if (mismatch) process.exit(1);

  return parts
    .join("\n")
    .replace(/\r?\n\s*/g, " ")
    .replace(/>\s+</g, "><")
    .trim();
}

const css = execFileSync(esbuild, [resolve(webDir, "index.css"), "--bundle", "--minify"], {
  encoding: "utf8",
}).trim();
const js = execFileSync(
  esbuild,
  [resolve(webDir, "index.js"), "--bundle", "--minify", "--format=iife", "--target=es2022"],
  { encoding: "utf8" },
).trim();
const tpl = stitchTemplates();
const shell = readFileSync(resolve(webDir, "index.html"), "utf8");

const safeJs = js.replace(/<\/script/gi, "<\\/script");
const html = `${shell
  .replace('<link rel="stylesheet" href="/index.css">', () => `<style>${css}</style>`)
  .replace("<!--EDICT_TEMPLATES-->", () => tpl)
  .replace('<script type="module" src="/index.js"></script>', () => `<script>${safeJs}</script>`)
  .replace(/\r?\n\s*/g, " ")
  .replace(/>\s+</g, "><")
  .trim()}\n`;

/** @param {string} s */
const sha256 = (s) => createHash("sha256").update(s, "utf8").digest("base64");
const csp = `default-src 'self'; img-src 'self' data:; style-src 'self' 'sha256-${sha256(css)}'; script-src 'self' 'sha256-${sha256(safeJs)}'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`;
const cacheUiDir = resolve(repoRoot, ".cache/ui");
mkdirSync(cacheUiDir, { recursive: true });
writeFileSync(resolve(cacheUiDir, "edict-mcp-dashboard.html"), html);
writeFileSync(resolve(cacheUiDir, "csp.txt"), csp);
console.log(`[ui] packed .cache/ui/edict-mcp-dashboard.html (${Buffer.byteLength(html)} B)`);
