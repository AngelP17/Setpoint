import { Card, SectionHeader } from "./cards";

const EXAMPLE = `{
  "schema": "setpoint.io/proof/v1",
  "plc": "line-1-printer-plc",
  "policy": "Alert",
  "target_register": 4002,
  "commit": "...",
  "captured_at": "...",
  "detection": {
    "registers_in_drift": 1,
    "auto_corrected": 0,
    "alert_violations": 0,
    "mock_write_attempts": 1
  },
  "verdict": "PASS or FAIL",
  "verdict_reasons": []
}`;

/** The console does not read proof runs, so this tab shows no verdict. */
export function ProofView() {
  return (
    <div className="space-y-8">
      <SectionHeader
        eyebrow="Verification"
        title="E2E proof"
        description="The hard invariant: an Alert-policy register is never auto-corrected. A proof run checks it, on a kind cluster with a simulated PLC."
      />

      <div className="grid grid-cols-1 gap-8 lg:grid-cols-12">
        <Card className="lg:col-span-5" title="No run is loaded here">
          <p className="text-xs leading-relaxed text-zinc-400">
            This console does not read proof runs. For a verdict, run{" "}
            <code className="font-mono text-zinc-300">make flagship-proof</code> and open{" "}
            <code className="font-mono text-zinc-300">artifacts/latest/proof.json</code>, or download it from
            the e2e proof workflow on GitHub.
          </p>
          <p className="mt-4 border-t border-zinc-900 pt-4 text-[11px] leading-relaxed text-zinc-500">
            Any write to an Alert-only register fails the run. Halt marks the resource Failed. It is an
            operator status, not a safety-certified emergency stop. Physical PLC validation is pending.
          </p>
        </Card>

        <Card
          title="proof.json format"
          description="Example of the file a run writes, not a result"
          className="lg:col-span-7"
        >
          <pre className="max-h-96 overflow-auto rounded-xl border border-zinc-800/80 bg-zinc-950 p-4 font-mono text-[11px] leading-[1.65] text-zinc-300">
            <code>{EXAMPLE}</code>
          </pre>
        </Card>
      </div>
    </div>
  );
}
