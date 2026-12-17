"""Offline verifier for the v3 requirement -> test -> evidence acceptance report.

Usage:
  python scripts/verify-v3.py --expected-commit <40|64 hex> --report <report.json>

The verifier never touches the network, Git, Codex or user homes. It emits one
strict JSON document on stdout and exits 0 (recommended), 1 (valid report but
not recommended) or 2 (invalid report, wrong commit or secret/canary detected).
"""
import argparse
import json
import re
import sys
from pathlib import Path

SCHEMA_VERSION = 1
TOOL = "verify-v3"
TEXT_ENCODING = "utf-8"

CRITERIA_IDS = (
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
)
CRITERIA_ID_SET = frozenset(CRITERIA_IDS)
TOP_LEVEL_FIELDS = frozenset({"schemaVersion", "commit", "criteria", "defects", "platforms"})
CRITERION_FIELDS = frozenset({"id", "requirement", "tests", "evidence", "result", "limitations"})
TEST_FIELDS = frozenset({"id", "status"})
DEFECT_FIELDS = frozenset({"id", "severity", "status", "summary"})
PLATFORM_FIELDS = frozenset({"platform", "decision", "evidence", "limitations"})

RESULTS = (
    "verified_native", "verified_offline", "implemented",
    "partial", "unsupported", "blocked", "failed",
)
DEMONSTRATED_RESULTS = frozenset({"verified_native", "verified_offline"})
TEST_STATUSES = frozenset({"passed", "failed", "skipped", "ignored", "omitted", "not_run", "flaky"})
DEFECT_SEVERITIES = frozenset({"critical", "high", "medium", "low"})
DEFECT_STATUSES = frozenset({"open", "closed"})
PLATFORM_DECISIONS = frozenset({"supported", "partial", "unsupported", "unknown", "blocked"})
OID_PATTERN = re.compile(r"^(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})$")

SECRET_PATTERNS = (
    ("private_key", re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")),
    ("aws_access_key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("github_token", re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b")),
    ("openai_key", re.compile(r"\bsk-[A-Za-z0-9_-]{16,}\b")),
    ("slack_token", re.compile(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b")),
    ("canary_token", re.compile(r"(?i)\b(?:canary|centinela)[-_][A-Za-z0-9][A-Za-z0-9_-]{3,}\b")),
    ("prefixed_canary", re.compile(r"(?i)\b[A-Za-z0-9]+[-_]canary[-_][A-Za-z0-9_-]{3,}\b")),
    ("canary_secret", re.compile(r"(?i)\bcanary[-_]?(?:secret|token|key|value)\b")),
)


class _JsonFormatError(Exception):
    def __init__(self, code):
        super().__init__(code)
        self.code = code


def _error(code, detail):
    return {"code": code, "detail": detail}


def _blocker(code, detail):
    return {"code": code, "detail": detail}


def _is_text(value):
    return isinstance(value, str) and bool(value.strip())


def _normalize_oid(value):
    if not isinstance(value, str) or OID_PATTERN.fullmatch(value) is None:
        return None
    return value.lower()


def _check_fields(obj, required, context, errors):
    keys = set(obj)
    for key in sorted(required - keys):
        errors.append(_error("MISSING_FIELD", f"{context}: missing field {key}"))
    if keys - required:
        errors.append(_error("UNKNOWN_FIELD", f"{context}: unexpected field"))


def _empty_summary():
    return {
        "requiredCriteria": len(CRITERIA_IDS),
        "presentCriteria": 0,
        "demonstratedCriteria": 0,
        "results": {name: 0 for name in RESULTS},
        "openCritical": 0,
        "openHigh": 0,
        "openDefects": 0,
        "platformsSupported": 0,
        "platformsTotal": 0,
    }


def _make_result(expected_commit, report_commit, errors, blockers, summary):
    errors = sorted(errors, key=lambda item: (item["code"], item["detail"]))
    blockers = sorted(blockers, key=lambda item: (item["code"], item["detail"]))
    valid = not errors
    recommended = valid and not blockers
    if not valid:
        verdict = "invalid"
    elif recommended:
        verdict = "recommended"
    else:
        verdict = "not_recommended"
    return {
        "schemaVersion": SCHEMA_VERSION,
        "tool": TOOL,
        "expectedCommit": expected_commit,
        "reportCommit": report_commit,
        "valid": valid,
        "productionRecommended": recommended,
        "verdict": verdict,
        "summary": summary,
        "errors": errors,
        "blockers": blockers,
    }


def _scan_secrets(raw_text):
    errors = []
    seen_rules = set()
    for rule, pattern in SECRET_PATTERNS:
        if rule not in seen_rules and pattern.search(raw_text):
            seen_rules.add(rule)
            errors.append(_error("SECRET_DETECTED", f"report contains forbidden pattern: {rule}"))
    return errors


def _strict_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise _JsonFormatError("DUPLICATE_JSON_KEY")
        obj[key] = value
    return obj


def _reject_constant(_value):
    raise _JsonFormatError("INVALID_JSON")


def _parse_strict_json(raw_text):
    try:
        return json.loads(raw_text, object_pairs_hook=_strict_object, parse_constant=_reject_constant)
    except _JsonFormatError:
        raise
    except (json.JSONDecodeError, ValueError):
        raise _JsonFormatError("INVALID_JSON") from None


def _validate_string_list(value, empty_code, invalid_code, label, errors, allow_empty=False):
    if not isinstance(value, list):
        errors.append(_error(invalid_code, f"{label}: expected a list of strings"))
        return []
    if not value and not allow_empty:
        errors.append(_error(empty_code, f"{label}: list must not be empty"))
        return []
    result = []
    valid = True
    for item in value:
        if not _is_text(item):
            errors.append(_error(invalid_code, f"{label}: every entry must be a non-empty string"))
            valid = False
            break
        result.append(item)
    return result if valid else []


def _validate_tests(value, label, errors):
    if not isinstance(value, list):
        errors.append(_error("INVALID_TESTS", f"{label}: tests must be a list"))
        return []
    if not value:
        errors.append(_error("TESTS_EMPTY", f"{label}: tests must not be empty"))
        return []
    statuses = []
    seen_ids = set()
    for index, test in enumerate(value):
        test_label = f"{label} test index {index}"
        if not isinstance(test, dict):
            errors.append(_error("INVALID_TEST", f"{test_label}: test must be an object"))
            continue
        _check_fields(test, TEST_FIELDS, test_label, errors)
        test_id = test.get("id")
        status = test.get("status")
        if not _is_text(test_id):
            errors.append(_error("INVALID_TEST", f"{test_label}: id must be a non-empty string"))
        elif test_id in seen_ids:
            errors.append(_error("DUPLICATE_TEST", f"{test_label}: duplicate test id"))
        else:
            seen_ids.add(test_id)
        if not isinstance(status, str) or status not in TEST_STATUSES:
            errors.append(_error("INVALID_TEST_STATUS", f"{test_label}: unsupported test status"))
        else:
            statuses.append(status)
    return statuses


def _validate_criterion(item, index, seen, errors, blockers, summary):
    if not isinstance(item, dict):
        errors.append(_error("INVALID_CRITERION", f"criterion index {index}: expected an object"))
        return
    criterion_id = item.get("id")
    if isinstance(criterion_id, str) and criterion_id in CRITERIA_ID_SET:
        label = criterion_id
    else:
        label = f"criterion index {index}"
    _check_fields(item, CRITERION_FIELDS, label, errors)

    if not _is_text(criterion_id):
        errors.append(_error("INVALID_CRITERION_ID", f"{label}: id must be a non-empty string"))
    elif criterion_id not in CRITERIA_ID_SET:
        errors.append(_error("UNKNOWN_CRITERION", f"{label}: criterion is not part of v3"))
    elif criterion_id in seen:
        errors.append(_error("DUPLICATE_CRITERION", f"{label}: criterion appears more than once"))
    else:
        seen.add(criterion_id)

    if not _is_text(item.get("requirement")):
        errors.append(_error("MISSING_REQUIREMENT", f"{label}: requirement must be a non-empty string"))

    statuses = _validate_tests(item.get("tests"), label, errors)
    evidence = _validate_string_list(
        item.get("evidence"), "EVIDENCE_EMPTY", "INVALID_EVIDENCE",
        label, errors, allow_empty=False,
    )
    _validate_string_list(
        item.get("limitations"), "INVALID_LIMITATIONS", "INVALID_LIMITATIONS",
        label, errors, allow_empty=True,
    )

    result = item.get("result")
    if not isinstance(result, str) or result not in RESULTS:
        errors.append(_error("INVALID_RESULT", f"{label}: result is not a supported status"))
        return
    summary["results"][result] += 1
    if result in DEMONSTRATED_RESULTS:
        if statuses and any(status != "passed" for status in statuses):
            errors.append(_error("TEST_NOT_PASSED", f"{label}: demonstrated result has a non-passed test"))
        if statuses and evidence and all(status == "passed" for status in statuses):
            summary["demonstratedCriteria"] += 1
    else:
        blockers.append(_blocker(
            "CRITERION_NOT_DEMONSTRATED",
            f"{label}: result {result} is not verified offline/native",
        ))


def _validate_criteria(data, errors, blockers, summary):
    criteria = data.get("criteria")
    if not isinstance(criteria, list):
        errors.append(_error("INVALID_CRITERIA", "criteria must be a list"))
        return
    seen = set()
    for index, item in enumerate(criteria):
        _validate_criterion(item, index, seen, errors, blockers, summary)
    summary["presentCriteria"] = len(seen)
    for criterion_id in CRITERIA_IDS:
        if criterion_id not in seen:
            errors.append(_error("MISSING_CRITERION", f"missing criterion {criterion_id}"))


def _validate_defects(data, errors, blockers, summary):
    defects = data.get("defects")
    if not isinstance(defects, list):
        errors.append(_error("INVALID_DEFECTS", "defects must be a list"))
        return
    seen = set()
    for index, item in enumerate(defects):
        label = f"defect index {index}"
        if not isinstance(item, dict):
            errors.append(_error("INVALID_DEFECT", f"{label}: expected an object"))
            continue
        _check_fields(item, DEFECT_FIELDS, label, errors)
        defect_id = item.get("id")
        if not _is_text(defect_id):
            errors.append(_error("INVALID_DEFECT", f"{label}: id must be a non-empty string"))
        elif defect_id in seen:
            errors.append(_error("DUPLICATE_DEFECT", f"{label}: duplicate defect id"))
        else:
            seen.add(defect_id)
        severity = item.get("severity")
        status = item.get("status")
        if not isinstance(severity, str) or severity not in DEFECT_SEVERITIES:
            errors.append(_error("INVALID_SEVERITY", f"{label}: unsupported severity"))
            severity = None
        if not isinstance(status, str) or status not in DEFECT_STATUSES:
            errors.append(_error("INVALID_DEFECT_STATUS", f"{label}: unsupported defect status"))
            status = None
        if not _is_text(item.get("summary")):
            errors.append(_error("INVALID_DEFECT", f"{label}: summary must be a non-empty string"))
        if status == "open":
            summary["openDefects"] += 1
            if severity == "critical":
                summary["openCritical"] += 1
            elif severity == "high":
                summary["openHigh"] += 1
            if severity in ("critical", "high"):
                blockers.append(_blocker(
                    "OPEN_HIGH_DEFECT",
                    f"open {severity} defect blocks production recommendation",
                ))


def _validate_platforms(data, errors, blockers, summary):
    platforms = data.get("platforms")
    if not isinstance(platforms, list):
        errors.append(_error("INVALID_PLATFORMS", "platforms must be a list"))
        return
    if not platforms:
        errors.append(_error("PLATFORMS_EMPTY", "platforms must include at least one decision"))
        return
    summary["platformsTotal"] = len(platforms)
    seen = set()
    supported = False
    for index, item in enumerate(platforms):
        label = f"platform index {index}"
        if not isinstance(item, dict):
            errors.append(_error("INVALID_PLATFORM", f"{label}: expected an object"))
            continue
        _check_fields(item, PLATFORM_FIELDS, label, errors)
        name = item.get("platform")
        if not _is_text(name):
            errors.append(_error("INVALID_PLATFORM", f"{label}: platform must be a non-empty string"))
        elif name in seen:
            errors.append(_error("DUPLICATE_PLATFORM", f"{label}: duplicate platform"))
        else:
            seen.add(name)
        decision = item.get("decision")
        if not isinstance(decision, str) or decision not in PLATFORM_DECISIONS:
            errors.append(_error("INVALID_PLATFORM_DECISION", f"{label}: unsupported decision"))
            decision = None
        _validate_string_list(
            item.get("evidence"), "PLATFORM_EVIDENCE_EMPTY", "INVALID_PLATFORM_EVIDENCE",
            label, errors, allow_empty=False,
        )
        _validate_string_list(
            item.get("limitations"), "INVALID_PLATFORM_LIMITATIONS", "INVALID_PLATFORM_LIMITATIONS",
            label, errors, allow_empty=True,
        )
        if decision == "supported":
            supported = True
            summary["platformsSupported"] += 1
        elif decision in ("partial", "unknown", "blocked"):
            blockers.append(_blocker(
                "PLATFORM_NOT_DECIDED",
                f"platform decision {decision} is not supported or explicitly unsupported",
            ))
    if not supported:
        blockers.append(_blocker(
            "NO_SUPPORTED_PLATFORM",
            "at least one platform must be explicitly supported",
        ))


def verify_data(data, expected_commit, raw_text=None):
    """Validate a decoded report and return a strict machine-readable result."""
    errors = []
    blockers = []
    summary = _empty_summary()
    expected_norm = _normalize_oid(expected_commit)
    if expected_norm is None:
        errors.append(_error("INVALID_COMMIT", "expected commit must be a full 40 or 64 hex OID"))
    report_commit = _normalize_oid(data.get("commit")) if isinstance(data, dict) else None
    if raw_text is None:
        try:
            scan_text = json.dumps(data, ensure_ascii=False, allow_nan=False)
        except (TypeError, ValueError):
            scan_text = repr(data)
        errors.extend(_scan_secrets(scan_text))
    else:
        errors.extend(_scan_secrets(raw_text))

    if not isinstance(data, dict):
        errors.append(_error("INVALID_REPORT", "report root must be a JSON object"))
        return _make_result(expected_norm, None, errors, blockers, summary)
    _check_fields(data, TOP_LEVEL_FIELDS, "report", errors)

    schema_version = data.get("schemaVersion")
    if type(schema_version) is not int or schema_version != SCHEMA_VERSION:
        errors.append(_error("INVALID_SCHEMA_VERSION", "schemaVersion must be 1"))

    if expected_norm is not None:
        if report_commit is None:
            errors.append(_error("INVALID_COMMIT", "report commit must be a full 40 or 64 hex OID"))
        elif report_commit != expected_norm:
            errors.append(_error("COMMIT_MISMATCH", "report commit does not match expected commit"))

    _validate_criteria(data, errors, blockers, summary)
    _validate_defects(data, errors, blockers, summary)
    _validate_platforms(data, errors, blockers, summary)
    return _make_result(expected_norm, report_commit, errors, blockers, summary)


def _early_failure(expected_commit, code, detail):
    expected_norm = _normalize_oid(expected_commit)
    errors = [_error(code, detail)]
    if expected_norm is None:
        errors.append(_error("INVALID_COMMIT", "expected commit must be a full 40 or 64 hex OID"))
    return _make_result(expected_norm, None, errors, [], _empty_summary())


def verify_file(expected_commit, report_path):
    """Read a local UTF-8 report file without following any network or external state."""
    try:
        raw_bytes = Path(report_path).read_bytes()
    except OSError:
        return _early_failure(expected_commit, "REPORT_UNREADABLE", "cannot read local report")
    try:
        raw_text = raw_bytes.decode("utf-8-sig")
    except UnicodeDecodeError:
        return _early_failure(expected_commit, "INVALID_ENCODING", "report must be UTF-8")
    secret_errors = _scan_secrets(raw_text)
    if secret_errors:
        return _make_result(
            _normalize_oid(expected_commit), None, secret_errors, [], _empty_summary(),
        )
    try:
        data = _parse_strict_json(raw_text)
    except _JsonFormatError as error:
        return _early_failure(expected_commit, error.code, "report is not strict JSON")
    return verify_data(data, expected_commit, raw_text=raw_text)


def _exit_code(result):
    if not result["valid"]:
        return 2
    return 0 if result["productionRecommended"] else 1


def _configure_streams():
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            try:
                stream.reconfigure(encoding=TEXT_ENCODING)
            except (OSError, ValueError):
                pass


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--expected-commit", required=True,
        help="full 40-character (SHA-1) or 64-character (SHA-256) Git OID",
    )
    parser.add_argument(
        "--report", "--report-path", dest="report", required=True,
        help="local path to the v3 traceability report JSON",
    )
    return parser.parse_args(argv)


def main(argv=None):
    _configure_streams()
    args = parse_args(argv)
    result = verify_file(args.expected_commit, args.report)
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return _exit_code(result)


if __name__ == "__main__":
    sys.exit(main())
