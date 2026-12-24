import type { ApiState, PlcView, RegisterView } from "./types";

export type RegisterState = "in sync" | "drift" | "not read";

export const registerState = (r: RegisterView): RegisterState =>
  r.currentValue === undefined ? "not read" : r.inSync ? "in sync" : "drift";

export interface Overall {
  tone: "ok" | "warn" | "fail" | "muted";
  label: string;
}

/** Healthy needs a live answer, at least one PLC, and a matching read of every register. */
export const overallState = (plcs: PlcView[], api: ApiState): Overall => {
  if (api === "loading") return { tone: "muted", label: "Loading" };
  if (api === "error") return { tone: "fail", label: "Unknown, the API returned an error" };
  if (api === "demo") return { tone: "muted", label: "Demo data, no cluster connected" };
  if (plcs.length === 0) return { tone: "muted", label: "No PLCs to check" };

  const states = plcs.flatMap((p) => p.registers.map(registerState));
  if (plcs.some((p) => p.phase === "Failed")) return { tone: "fail", label: "A PLC has failed" };
  if (states.includes("drift")) return { tone: "warn", label: "Drift detected" };
  if (states.length === 0 || states.includes("not read") || plcs.some((p) => p.phase !== "Connected")) {
    return { tone: "warn", label: "Some registers have no reading yet" };
  }
  return { tone: "ok", label: "All registers in sync" };
};
