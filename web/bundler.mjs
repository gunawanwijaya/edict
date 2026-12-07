// @ts-check

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";

const esbuild = process.env.ESBUILD_BIN || ".cache/bin/esbuild";

const css = execFileSync(esbuild, ["web/index.css", "--bundle", "--minify"], {
  encoding: "utf8",
}).trim();
const js = execFileSync(esbuild, ["web/index.js", "--bundle", "--minify", "--format=iife", "--target=es2022"], {
  encoding: "utf8",
}).trim();
const tpl = readFileSync("web/templates.html", "utf8").replace(/>\s+</g, "><").trim();
const shell = readFileSync("web/index.html", "utf8");

const safeJs = js.replace(/<\/script/gi, "<\\/script");
const html = `${shell
  .replace('<link rel="stylesheet" href="/index.css">', () => `<style>${css}</style>`)
  .replace("<!--EDICT_TEMPLATES-->", () => tpl)
  .replace('<script type="module" src="/index.js"></script>', () => `<script>${safeJs}</script>`)
  .replace(/>\s+</g, "><")
  .trim()}\n`;

/** @param {string} s */
const sha256 = (s) => createHash("sha256").update(s, "utf8").digest("base64");
const csp = `default-src 'self'; img-src 'self' data:; style-src 'self' 'sha256-${sha256(css)}'; script-src 'self' 'sha256-${sha256(safeJs)}'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`;
const cspRs = `pub(in crate::mcp) const UI_CSP: &str = "${csp}";\n`;

mkdirSync(".cache/ui", { recursive: true });
writeFileSync("src/mcp/ui.min.html", html);
writeFileSync("src/mcp/ui_csp.rs", cspRs);
writeFileSync(".cache/ui/ui.min.html", html);
writeFileSync(".cache/ui/ui_csp.rs", cspRs);
console.log(`[ui] packed src/mcp/ui.min.html + .cache/ui/ui.min.html (${Buffer.byteLength(html)} B)`);
