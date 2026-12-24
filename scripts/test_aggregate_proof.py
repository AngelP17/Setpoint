#!/usr/bin/env python3
"""Runs aggregate-proof.sh on made-up artifacts: complete ones pass, each gap fails."""
import json
import os
import pathlib
import subprocess
import tempfile

SCRIPT = pathlib.Path(__file__).with_name("aggregate-proof.sh")
CASES = {
    # policy: (address, normal value, injected value, event, final phase)
    "Auto": (4001, 2500, 3500, "DriftDetected", "Connected"),
    "Alert": (4002, 1200, 9999, "DriftDetected", "DriftDetected"),
    "Halt": (4003, 0, 1, "HaltTriggered", "Failed"),
}


def artifacts(directory, policy):
    address, normal, injected, event, phase = CASES[policy]
    fixed = policy == "Auto"

    def status(name, phase, value, drifts, fixes):
        register = {
            "address": address, "strategy": policy, "currentValue": value,
            "inSync": value == normal, "driftEvents": drifts, "correctionsApplied": fixes,
        }
        (directory / name).write_text(json.dumps({"status": {"phase": phase, "registers": [register]}}))

    after = normal if fixed else injected
    status("drift-before.json", "Connected", normal, 0, 0)
    status("drift-after.json", phase, after, 1 if fixed else 9, 1 if fixed else 0)
    (directory / "plc-readback.json").write_text(
        json.dumps({"before": normal, "after": after, "samples": [after]}))
    writes = [injected, normal] if fixed else [injected]
    (directory / "mock-plc.log").write_text(
        "".join(f"MODBUS_WRITE_ATTEMPT address={address} value={v}\n" for v in writes))
    (directory / "prometheus-metrics.txt").write_text(
        f'setpoint_drift_events_total{{plc="p",register="r",strategy="{policy}"}} 9\n')
    (directory / "kubernetes-events.txt").write_text(f"1s Warning {event} industrialplc/p note\n")


def verdict(policy, break_it=None):
    with tempfile.TemporaryDirectory() as tmp:
        directory = pathlib.Path(tmp)
        artifacts(directory, policy)
        if break_it:
            name, text = break_it
            (directory / name).write_text(text)
        address, _, injected, _, _ = CASES[policy]
        subprocess.run(["bash", str(SCRIPT)], check=True, stdout=subprocess.DEVNULL, env={
            **os.environ, "ARTIFACTS_DIR": tmp, "PROOF_POLICY": policy,
            "DRIFT_REGISTER": str(address), "DRIFT_VALUE": str(injected)})
        return json.loads((directory / "proof.json").read_text())


for policy in CASES:
    assert verdict(policy)["verdict"] == "PASS", verdict(policy)
    for gap in [
        ("prometheus-metrics.txt", "# Captured, and empty\n"),
        ("prometheus-metrics.txt", f'setpoint_drift_events_total{{strategy="{policy}"}} 0\n'),
        ("kubernetes-events.txt", "No resources found in default namespace.\n"),
        ("mock-plc.log", ""),
    ]:
        assert verdict(policy, gap)["verdict"] == "FAIL", (policy, gap)

# A register that could not be read is unknown. It is not counted as drift.
with tempfile.TemporaryDirectory() as tmp:
    artifacts(pathlib.Path(tmp), "Alert")
    after = json.loads((pathlib.Path(tmp) / "drift-after.json").read_text())
after["status"]["registers"].append({"address": 4009, "strategy": "Alert", "inSync": False})
proof = verdict("Alert", ("drift-after.json", json.dumps(after)))
assert proof["detection"]["registers_in_drift"] == 1, proof
print("aggregate-proof.sh: 3 complete runs pass, 12 incomplete runs fail")
