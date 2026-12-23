# artifacts/

This directory holds proof artifacts produced by the flagship proof run.

## Lifecycle

`make flagship-proof` runs `scripts/prove-all-policies.sh`, which runs `scripts/flagship-proof.sh` once each for Auto, Alert and Halt against the `kind-setpoint-e2e` context. The run writes:

- `artifacts/latest/proof.json`: the combined verdict, `{"verdict": "PASS", "policies": [{"policy": "Auto", "verdict": "PASS"}, ...]}`
- `artifacts/latest/<Policy>/`: the files below for that policy

`make proof-cleanup` removes the resources from the cluster.

| File | Producer | Contents |
| ---- | -------- | -------- |
| `drift-before.json`, `drift-after.json` | `kubectl get industrialplc ... -o json` | Status before the injected write and after the observation window |
| `plc-readback.json` | `scripts/modbus-proof.py` | Register values read independently of the operator |
| `mock-plc.log` | `kubectl logs deployment/setpoint-mock-plc` | Every write the simulated PLC received |
| `prometheus-metrics.txt` | `scripts/capture-metrics.sh` | `/metrics` scrape, filtered to `setpoint_*` |
| `kubernetes-events.txt` | `kubectl get events` | Events on the resource |
| `operator-logs.txt` | `kubectl logs ... --tail=200` | Last 200 operator log lines |
| `port-forward.log` | `kubectl port-forward` | Tunnel used for the injected write |
| `proof.json` | `scripts/aggregate-proof.sh` | Machine-readable verdict for the policy |
| `report.md` | `scripts/generate-report.sh` | Human-readable summary |

The fields and pass conditions are in [docs/proof.md](../docs/proof.md).
