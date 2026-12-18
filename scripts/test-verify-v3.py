"""Offline regressions for the v3 traceability verifier. Run with Python 3."""
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "verify-v3.py"
COMMIT = "a" * 40
SHA256_COMMIT = "b" * 64

CRITERIA_IDS = [
    "M14.5-T1", "M14.5-T2", "M14.5-T3", "M14.5-T4", "M14.5-T5",
    "M15-T1", "M15-T2", "M15-T3", "M15-T4", "M15-T5",
    "M16-T1", "M16-T2", "M16-T3", "M16-T4",
    "M17-T1", "M17-T2", "M17-T3", "M17-T4", "M17-T5",
    "M18-T1", "M18-T2", "M18-T3", "M18-T4", "M18-T5",
    "M19-T1", "M19-T2", "M19-T3", "M19-T4", "M19-T5",
    "M20-T1", "M20-T2", "M20-T3", "M20-T4", "M20-T5",
    "M21-T1", "M21-T2", "M21-T3", "M21-T4", "M21-T5",
    "M22-T1", "M22-T2", "M22-T3", "M22-T4", "M22-T5",
    "M23-T1", "M23-T2", "M23-T3", "M23-T4", "M23-T5",
]


def make_criterion(criterion_id, result="verified_offline", test_status="passed"):
    return {
        "id": criterion_id,
        "requirement": f"Requisito {criterion_id}",
        "tests": [{"id": f"test_{criterion_id.lower().replace('-', '_').replace('.', '_')}",
                   "status": test_status}],
        "evidence": [f"specs/evidence/v3/{criterion_id}.md#caso"],
        "result": result,
        "limitations": [] if result in ("verified_offline", "verified_native") else [
            "Cobertura pendiente documentada"
        ],
    }


def make_report(commit=COMMIT, result="verified_offline", **overrides):
    report = {
        "schemaVersion": 1,
        "commit": commit,
        "criteria": [make_criterion(item, result) for item in CRITERIA_IDS],
        "defects": [],
        "platforms": [
            {
                "platform": "windows",
                "decision": "supported",
                "evidence": ["specs/evidence/v3/M23-windows.md"],
                "limitations": [],
            },
            {
                "platform": "linux",
                "decision": "supported",
                "evidence": ["specs/evidence/v3/M23-linux.md"],
                "limitations": [],
            },
        ],
    }
    report.update(overrides)
    return report


def run_cli(report_path, expected_commit=COMMIT):
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--expected-commit", expected_commit,
         "--report", str(report_path)],
        capture_output=True,
        check=False,
    )


class VerifierCliTests(unittest.TestCase):
    def write_report(self, directory, report):
        path = Path(directory) / "report.json"
        path.write_text(json.dumps(report, ensure_ascii=False), encoding="utf-8")
        return path

    def invoke(self, report, expected_commit=COMMIT):
        with tempfile.TemporaryDirectory(prefix="codex-wf-verify-") as directory:
            path = self.write_report(directory, report)
            completed = run_cli(path, expected_commit)
        self.assertTrue(completed.stdout, completed.stderr.decode("utf-8", "replace"))
        payload = json.loads(completed.stdout.decode("utf-8"))
        return completed.returncode, payload

    def test_full_offline_report_recommends_production(self):
        code, payload = self.invoke(make_report())
        self.assertEqual(code, 0)
        self.assertTrue(payload["valid"])
        self.assertTrue(payload["productionRecommended"])
        self.assertEqual(payload["verdict"], "recommended")
        self.assertEqual(payload["summary"]["requiredCriteria"], len(CRITERIA_IDS))
        self.assertEqual(payload["summary"]["demonstratedCriteria"], len(CRITERIA_IDS))
        self.assertEqual(payload["errors"], [])
        self.assertEqual(payload["blockers"], [])

    def test_accepts_partial_statuses_without_recommending_production(self):
        report = make_report()
        partial_results = ["implemented", "partial", "unsupported", "blocked", "failed"]
        for criterion, result in zip(report["criteria"], partial_results):
            criterion["result"] = result
            criterion["tests"][0]["status"] = "not_run"
            criterion["limitations"] = ["Pendiente de cierre"]
        code, payload = self.invoke(report)
        self.assertEqual(code, 1)
        self.assertTrue(payload["valid"])
        self.assertFalse(payload["productionRecommended"])
        self.assertEqual(payload["verdict"], "not_recommended")
        self.assertEqual(payload["errors"], [])
        codes = {blocker["code"] for blocker in payload["blockers"]}
        self.assertIn("CRITERION_NOT_DEMONSTRATED", codes)

    def test_mandatory_criterion_without_evidence_fails(self):
        report = make_report()
        report["criteria"][0]["evidence"] = []
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        self.assertFalse(payload["valid"])
        self.assertFalse(payload["productionRecommended"])
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("EVIDENCE_EMPTY", codes)

    def test_missing_criterion_fails(self):
        report = make_report()
        report["criteria"] = report["criteria"][:-1]
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("MISSING_CRITERION", codes)

    def test_report_from_another_commit_fails(self):
        report = make_report(commit="c" * 40)
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        self.assertFalse(payload["valid"])
        self.assertFalse(payload["productionRecommended"])
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("COMMIT_MISMATCH", codes)

    def test_skipped_or_omitted_test_presented_as_success_fails(self):
        for status in ("skipped", "ignored", "omitted", "not_run", "failed", "flaky"):
            report = make_report()
            report["criteria"][5]["tests"][0]["status"] = status
            code, payload = self.invoke(report)
            self.assertEqual(code, 2, status)
            self.assertFalse(payload["valid"], status)
            codes = {error["code"] for error in payload["errors"]}
            self.assertIn("TEST_NOT_PASSED", codes, status)

    def test_matching_multiple_patterns_returns_one_fixed_diagnostic(self):
        report = make_report()
        report["criteria"][0]["limitations"] = ["canary_secret_12345", "canary-token-abcde"]
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        self.assertEqual(payload["errors"], [
            {"code": "SECRET_DETECTED", "detail": "report contains a forbidden pattern"}
        ])

    def test_canary_secret_fails_without_leaking_value(self):
        canary = "canary_secret_7f3a9c2d4e"
        report = make_report()
        report["criteria"][3]["limitations"] = [f"No publicar {canary}"]
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        self.assertFalse(payload["valid"])
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("SECRET_DETECTED", codes)
        self.assertNotIn(canary, json.dumps(payload, ensure_ascii=False))

    def test_common_credential_pattern_is_rejected(self):
        token = "ghp_" + "A1b2C3d4E5" * 3
        report = make_report()
        report["platforms"][0]["evidence"].append(token)
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("SECRET_DETECTED", codes)
        self.assertNotIn(token, json.dumps(payload, ensure_ascii=False))

    def test_open_critical_or_high_defect_blocks_production(self):
        for severity in ("critical", "high"):
            report = make_report()
            report["defects"] = [{
                "id": "D-1",
                "severity": severity,
                "status": "open",
                "summary": "Defecto sintetico",
            }]
            code, payload = self.invoke(report)
            self.assertEqual(code, 1, severity)
            self.assertTrue(payload["valid"], severity)
            self.assertFalse(payload["productionRecommended"], severity)
            codes = {blocker["code"] for blocker in payload["blockers"]}
            self.assertIn("OPEN_HIGH_DEFECT", codes, severity)

    def test_closed_and_low_defects_do_not_block_production(self):
        report = make_report()
        report["defects"] = [
            {"id": "D-1", "severity": "critical", "status": "closed", "summary": "Cerrado"},
            {"id": "D-2", "severity": "medium", "status": "open", "summary": "Medio abierto"},
        ]
        code, payload = self.invoke(report)
        self.assertEqual(code, 0)
        self.assertTrue(payload["productionRecommended"])
        self.assertEqual(payload["summary"]["openCritical"], 0)
        self.assertEqual(payload["summary"]["openDefects"], 1)

    def test_platform_unknown_or_blocked_blocks_production(self):
        for decision in ("unknown", "blocked", "partial"):
            report = make_report()
            report["platforms"][1]["decision"] = decision
            code, payload = self.invoke(report)
            self.assertEqual(code, 1, decision)
            self.assertTrue(payload["valid"], decision)
            self.assertFalse(payload["productionRecommended"], decision)
            codes = {blocker["code"] for blocker in payload["blockers"]}
            self.assertIn("PLATFORM_NOT_DECIDED", codes, decision)

    def test_sha256_commit_and_utf8_content_are_supported(self):
        report = make_report(commit=SHA256_COMMIT)
        report["criteria"][0]["requirement"] = "Requisito con acentos: ñ, á, ü y símbolos ✓"
        code, payload = self.invoke(report, SHA256_COMMIT)
        self.assertEqual(code, 0)
        self.assertEqual(payload["reportCommit"], SHA256_COMMIT)
        self.assertTrue(payload["productionRecommended"])

    def test_uppercase_commit_matches_case_insensitively(self):
        report = make_report(commit=COMMIT.upper())
        code, payload = self.invoke(report)
        self.assertEqual(code, 0)
        self.assertEqual(payload["reportCommit"], COMMIT)

    def test_unknown_field_and_invalid_result_are_rejected(self):
        report = make_report()
        report["criteria"][0]["result"] = "green"
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("INVALID_RESULT", codes)

        report = make_report()
        report["unexpected"] = True
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("UNKNOWN_FIELD", codes)

    def test_duplicate_and_unknown_criteria_are_rejected(self):
        report = make_report()
        report["criteria"].append(report["criteria"][0])
        report["criteria"][1]["id"] = "M99-T1"
        code, payload = self.invoke(report)
        self.assertEqual(code, 2)
        codes = {error["code"] for error in payload["errors"]}
        self.assertIn("DUPLICATE_CRITERION", codes)
        self.assertIn("UNKNOWN_CRITERION", codes)

    def test_invalid_json_and_bad_expected_commit_fail_machine_readably(self):
        with tempfile.TemporaryDirectory(prefix="codex-wf-verify-") as directory:
            path = Path(directory) / "broken.json"
            path.write_text("{not json", encoding="utf-8")
            completed = run_cli(path)
            self.assertEqual(completed.returncode, 2)
            payload = json.loads(completed.stdout.decode("utf-8"))
            self.assertIn("INVALID_JSON", {e["code"] for e in payload["errors"]})

            valid = self.write_report(directory, make_report())
            completed = run_cli(valid, "xyz")
            self.assertEqual(completed.returncode, 2)
            payload = json.loads(completed.stdout.decode("utf-8"))
            self.assertIn("INVALID_COMMIT", {e["code"] for e in payload["errors"]})

    def test_missing_report_file_fails_machine_readably(self):
        with tempfile.TemporaryDirectory(prefix="codex-wf-verify-") as directory:
            missing = Path(directory) / "missing.json"
            completed = run_cli(missing)
        self.assertEqual(completed.returncode, 2)
        payload = json.loads(completed.stdout.decode("utf-8"))
        self.assertIn("REPORT_UNREADABLE", {e["code"] for e in payload["errors"]})

    def test_migration_guide_documents_schema_changes_and_risks(self):
        guide = (ROOT / "docs" / "migration-v3.md").read_text(encoding="utf-8")
        for phrase in ("schemaVersion", "M23-T5", "v2", "Reversión",
                       "Riesgos", "--expected-commit", "--report"):
            self.assertIn(phrase, guide)


class VerifierModuleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("verify_v3", SCRIPT)
        cls.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.module)

    def test_validate_report_function_is_reusable_offline(self):
        result = self.module.verify_data(make_report(), COMMIT)
        self.assertTrue(result["valid"])
        self.assertTrue(result["productionRecommended"])

    def test_secret_scanner_does_not_flag_git_hashes(self):
        report = make_report()
        result = self.module.verify_data(report, COMMIT)
        self.assertTrue(result["valid"])
        self.assertEqual(result["errors"], [])


if __name__ == "__main__":
    unittest.main()
