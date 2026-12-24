import assert from "node:assert/strict";
import { test } from "node:test";
import { fetchPlcs, triggerSync } from "../app/console/_lib/api.ts";
import { overallState } from "../app/console/_lib/health.ts";
import { toPlcViews } from "../app/console/_lib/mappers.ts";

const answer = (body: unknown, status = 200) => {
  globalThis.fetch = async () => new Response(JSON.stringify(body), { status });
};

const plc = (phase: string, register?: Record<string, unknown>) => ({
  metadata: { name: "line-1", namespace: "default" },
  spec: { deviceAddress: "10.0.0.5", port: 502, registers: [{ name: "speed", address: 4001, desiredValue: 2500 }] },
  status: { phase, registers: register ? [{ name: "speed", ...register }] : [] },
});

test("reads the list the API really sends", async () => {
  answer({ items: [plc("Connected", { currentValue: 2500, inSync: true })], count: 1, source: "kubernetes" });
  const res = await fetchPlcs();
  assert.equal(res.state, "live");
  assert.equal(overallState(toPlcViews(res.data), res.state).tone, "ok");

  answer({ items: [], count: 0, source: "kubernetes" });
  assert.equal((await fetchPlcs()).state, "empty");
  answer({ error: "internal_error" }, 500);
  assert.equal((await fetchPlcs()).state, "error");
});

test("only a live, matching read of every register is healthy", () => {
  const good = toPlcViews([plc("Connected", { currentValue: 2500, inSync: true })]);
  assert.equal(overallState(good, "live").tone, "ok");
  for (const api of ["demo", "loading", "error"] as const) {
    assert.notEqual(overallState(good, api).tone, "ok", api);
  }
  assert.notEqual(overallState([], "empty").tone, "ok");
  for (const bad of [
    plc("Pending"),
    plc("Connecting", { inSync: true }),
    plc("Failed", { currentValue: 2500, inSync: true }),
    plc("DriftDetected", { currentValue: 900, inSync: false }),
  ]) {
    assert.notEqual(overallState(toPlcViews([bad]), "live").tone, "ok", bad.status.phase);
  }
});

test("a sync request is only reported as sent when the API says so", async () => {
  answer({ status: "success", message: "patched" });
  assert.equal((await triggerSync("default", "line-1")).data?.status, "success");
  answer({});
  assert.equal((await triggerSync("default", "line-1")).state, "error");
});
