import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const OP_ABI_VERSION = 0;
const OP_AMEND = 1;
const OP_CHECK_BATCH = 2;
const OP_CLEAR = 3;
const OP_PRUNE_HISTORY = 7;
const OP_FSA_START = 8;
const OP_FSA_STEP = 9;
const OP_PEEK = 10;

const enc = new TextEncoder();
const dec = new TextDecoder();

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const wasmPath = path.join(
  root,
  "target/wasm32-unknown-unknown/release/exert.wasm"
);

let exportsRef = null;

function readStr(ptr, len) {
  if (!ptr || len === 0) return "";
  return dec.decode(new Uint8Array(exportsRef.memory.buffer, ptr, len));
}

function readU32LE(buf) {
  return new DataView(buf.buffer, buf.byteOffset, buf.byteLength).getUint32(0, true);
}

function hostValidate(opP, opL, argP, argL, usrP, usrL) {
  const op = readStr(opP, opL);
  const arg = readStr(argP, argL);
  const usr = readStr(usrP, usrL);

  if (op === "js.semver_major") {
    const major = usr.split(".")[0];
    return major === arg ? 0 : 41;
  }
  if (op === "js.json_field") {
    try {
      const [key, expected] = arg.split("=");
      const obj = JSON.parse(usr);
      return String(obj?.[key]) === expected ? 0 : 42;
    } catch {
      return 43;
    }
  }
  return 404;
}

function callExert(op, payloadBytes = new Uint8Array(0)) {
  const len = payloadBytes.length;
  const inPtr = len > 0 ? exportsRef.alloc(len) : 0;
  if (len > 0) {
    new Uint8Array(exportsRef.memory.buffer, inPtr, len).set(payloadBytes);
  }
  const packed = BigInt.asUintN(64, exportsRef.exert_call(op, inPtr, len));
  if (len > 0) exportsRef.dealloc(inPtr, len);

  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const raw = new Uint8Array(exportsRef.memory.buffer, outPtr, outLen).slice();
  if (outLen > 0) exportsRef.dealloc(outPtr, outLen);

  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  return { code: view.getInt32(0, true), body: raw.subarray(4) };
}

const wasmBytes = fs.readFileSync(wasmPath);
const { instance } = await WebAssembly.instantiate(wasmBytes, {
  exert: { host_validate: hostValidate },
});
exportsRef = instance.exports;

console.log("WASM ABI version:", readU32LE(callExert(OP_ABI_VERSION).body));

callExert(OP_CLEAR);

const rules = `kind,id,on,op,args,edges,meta
G,pkg.ver,1,js.semver_major,2,,
G,pkg.manifest,1,js.json_field,private=false,cites:pkg.ver,
G,pkg.size_kb,1,within,1..250,,
S,gate,1,release.verify,pkg.ver|pkg.manifest|pkg.size_kb,on_pass:publish,start=1
S,publish,1,release.publish,,,
`;
callExert(OP_AMEND, enc.encode(rules));

// Amend pkg.size_kb to 500 KB (creates H snapshot pkg.size_kb@1)
callExert(
  OP_AMEND,
  enc.encode("kind,id,op,args,decision\nG,pkg.size_kb,within,1..500,bundle bump\n")
);

const facts =
  'pkg.ver,2.4.1\npkg.manifest,"{""private"":false}"\npkg.size_kb,320\n';
const batch = callExert(OP_CHECK_BATCH, enc.encode(facts));
console.log("batch code:", batch.code, "\n" + dec.decode(batch.body).trim());

console.log("FSA start:", dec.decode(callExert(OP_FSA_START).body));

const peek = callExert(
  OP_PEEK,
  enc.encode(`kind,id,on,op\nS,publish,0,release.publish\n---\n${facts}`)
);
console.log("peek:", dec.decode(peek.body));

console.log(
  "step 1:",
  dec.decode(callExert(OP_FSA_STEP, enc.encode(`mutated=0\n${facts}`)).body)
);
console.log(
  "step 2:",
  dec.decode(callExert(OP_FSA_STEP, enc.encode("mutated=0\n")).body)
);

console.log("pruned history rows:", readU32LE(callExert(OP_PRUNE_HISTORY).body));
