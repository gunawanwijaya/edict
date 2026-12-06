import { check, sleep } from "k6";
import http from "k6/http";

const BASE = __ENV.EDICT_URL || "http://127.0.0.1:4200";

export const options = {
  stages: [
    { duration: "5s", target: 10 },
    { duration: "15s", target: 25 },
    { duration: "5s", target: 0 },
  ],
  thresholds: {
    http_req_failed: ["rate<0.01"],
    http_req_duration: ["p(95)<100"],
  },
};

export default function () {
  const r1 = http.get(`${BASE}/api/meta`);
  check(r1, { "meta 200": (r) => r.status === 200 });

  const r2 = http.get(`${BASE}/api/edict`);
  check(r2, { "edict 200": (r) => r.status === 200 });

  const r3 = http.post(
    `${BASE}/mcp`,
    JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
    { headers: { "Content-Type": "application/json" } }
  );
  check(r3, { "mcp tools/list 200": (r) => r.status === 200 });

  sleep(0.1);
}
