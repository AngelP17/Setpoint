#!/usr/bin/env python3
"""Collect commit-bound policy proofs into one fail-closed CI verdict."""
import argparse
import json
from pathlib import Path
import tempfile
import unittest

POLICIES = {"Auto": (4001, 2), "Alert": (4002, 1), "Halt": (4003, 1)}


def collect(directory, commit, matrix_result):
    results = []
    for policy, (register, writes) in POLICIES.items():
        path = directory / f"setpoint-proof-{policy}-{commit}" / "proof.json"
        reasons = []
        try:
            proof = json.loads(path.read_text(encoding="utf-8"))
            expected = {
                "schema": "setpoint.io/proof/v1",
                "policy": policy,
                "target_register": register,
                "commit": commit,
                "verdict": "PASS",
            }
            if not isinstance(proof, dict):
                raise ValueError("proof is not a JSON object")
            for key, value in expected.items():
                if proof.get(key) != value:
                    reasons.append(f"{key}: expected {value!r}, got {proof.get(key)!r}")
            detection = proof.get("detection")
            if not isinstance(detection, dict):
                reasons.append("missing detection object")
            else:
                for key, value in {"alert_violations": 0, "mock_write_attempts": writes}.items():
                    if type(detection.get(key)) is not int or detection[key] != value:
                        reasons.append(f"{key}: expected {value}, got {detection.get(key)!r}")
        except (OSError, ValueError) as error:
            reasons.append(str(error))
        results.append({"policy": policy, "register": register, "verdict": "FAIL" if reasons else "PASS",
                        "reasons": reasons, "artifact": path.parent.name})
    passed = matrix_result == "success" and all(row["verdict"] == "PASS" for row in results)
    return {"schema": "setpoint.io/combined-proof/v1", "commit": commit,
            "matrix_result": matrix_result, "verdict": "PASS" if passed else "FAIL",
            "policies": results}


class CollectorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.commit = "test-commit"
        for policy, (register, writes) in POLICIES.items():
            self.write(policy, {"schema": "setpoint.io/proof/v1", "policy": policy,
                                "target_register": register, "commit": self.commit, "verdict": "PASS",
                                "detection": {"alert_violations": 0, "mock_write_attempts": writes}})

    def path(self, policy):
        return self.directory / f"setpoint-proof-{policy}-{self.commit}" / "proof.json"

    def write(self, policy, proof):
        path = self.path(policy)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(proof), encoding="utf-8")

    def result(self, matrix_result="success"):
        return collect(self.directory, self.commit, matrix_result)["verdict"]

    def test_all_pass(self):
        self.assertEqual(self.result(), "PASS")

    def test_missing(self):
        self.path("Halt").unlink()
        self.assertEqual(self.result(), "FAIL")

    def test_mismatch(self):
        proof = json.loads(self.path("Auto").read_text())
        proof["commit"] = "wrong"
        self.write("Auto", proof)
        self.assertEqual(self.result(), "FAIL")

    def test_bad_detection(self):
        proof = json.loads(self.path("Alert").read_text())
        proof["detection"]["mock_write_attempts"] = 2
        self.write("Alert", proof)
        self.assertEqual(self.result(), "FAIL")

    def test_matrix_failure(self):
        self.assertEqual(self.result("failure"), "FAIL")

    def test_malformed(self):
        self.path("Halt").write_text("not json")
        self.assertEqual(self.result(), "FAIL")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--commit")
    parser.add_argument("--matrix-result")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(CollectorTests)
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    if not all((args.input, args.output, args.commit, args.matrix_result)):
        parser.error("--input, --output, --commit and --matrix-result are required")
    verdict = collect(args.input, args.commit, args.matrix_result)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(verdict, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(verdict, indent=2))
    return 0 if verdict["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
