#!/usr/bin/env python3
"""Offline M23-T3 benchmark comparison for two precompiled test binaries.

Usage:
    python scripts/bench-v3.py <base-binary> <candidate-binary>

Build the integration test binary first for the v2 baseline (f7e63ac) and for the
candidate, then pass the two precompiled `m23_bench` test executables. The Rust
harness is opt-in: this script sets CODEX_WF_BENCH=1 and selects each case via
CODEX_WF_BENCH_CASE. It never starts Codex, processes or network from the engine;
the only child processes are the two benchmark test executables.

Each binary runs once per case and series. Every subprocess executes one warmup
and ten measured repetitions. Two series are collected per binary and case, with
the base/candidate order reversed in the second series. The script reports p50,
p95, dispersion, process peak memory, I/O and cancellation latency. A repeated
candidate regression above 15% in both series and any terminal-event loss make
the script exit non-zero.
"""
from __future__ import annotations

import argparse
import ctypes
import json
import math
import os
import subprocess
import sys
import time

try:
    import resource
except ImportError:  # Windows has no resource module.
    resource = None

RESULT_PREFIX = "M23_BENCH_RESULT "
RESULT_PREFIX_LINE = "m23_bench"
OPT_IN_ENV = "CODEX_WF_BENCH"
CASE_ENV = "CODEX_WF_BENCH_CASE"
SERIES_ENV = "CODEX_WF_BENCH_SERIES"
WARMUP_RUNS = 1
REPETITIONS = 10
SERIES = (1, 2)
REGRESSION_PERCENT = 15.0
CASES = (
    "concurrency-1",
    "concurrency-6",
    "concurrency-16",
    "cancel-16",
    "replay-4096",
)


if os.name == "nt":
    class _ProcessMemoryCounters(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_uint32),
            ("PageFaultCount", ctypes.c_uint32),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    class _IoCounters(ctypes.Structure):
        _fields_ = [
            ("ReadOperationCount", ctypes.c_uint64),
            ("WriteOperationCount", ctypes.c_uint64),
            ("OtherOperationCount", ctypes.c_uint64),
            ("ReadTransferCount", ctypes.c_uint64),
            ("WriteTransferCount", ctypes.c_uint64),
            ("OtherTransferCount", ctypes.c_uint64),
        ]


class _WindowsSampler:
    """Reads process peak memory and transfer counters through ctypes."""

    PROCESS_QUERY_INFORMATION = 0x0400
    PROCESS_VM_READ = 0x0010

    def __init__(self, pid):
        self._kernel32 = None
        self._psapi = None
        self._handle = None
        self._peak = 0
        self._read = 0
        self._write = 0
        self._mode = "windows-ctypes-unavailable"
        try:
            kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
            psapi = ctypes.WinDLL("psapi", use_last_error=True)
            kernel32.OpenProcess.argtypes = [
                ctypes.c_uint32,
                ctypes.c_int,
                ctypes.c_uint32,
            ]
            kernel32.OpenProcess.restype = ctypes.c_void_p
            kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
            kernel32.CloseHandle.restype = ctypes.c_int
            kernel32.GetProcessIoCounters.argtypes = [
                ctypes.c_void_p,
                ctypes.POINTER(_IoCounters),
            ]
            kernel32.GetProcessIoCounters.restype = ctypes.c_int
            psapi.GetProcessMemoryInfo.argtypes = [
                ctypes.c_void_p,
                ctypes.POINTER(_ProcessMemoryCounters),
                ctypes.c_uint32,
            ]
            psapi.GetProcessMemoryInfo.restype = ctypes.c_int
            access = self.PROCESS_QUERY_INFORMATION | self.PROCESS_VM_READ
            handle = kernel32.OpenProcess(access, 0, int(pid))
            if handle:
                self._kernel32 = kernel32
                self._psapi = psapi
                self._handle = handle
                self._mode = "windows-ctypes"
        except (AttributeError, OSError, ValueError):
            self._handle = None

    def sample(self):
        if not self._handle:
            return
        counters = _ProcessMemoryCounters()
        counters.cb = ctypes.sizeof(_ProcessMemoryCounters)
        if self._psapi.GetProcessMemoryInfo(
            self._handle, ctypes.byref(counters), counters.cb
        ):
            self._peak = max(self._peak, int(counters.PeakWorkingSetSize))
        io_counters = _IoCounters()
        if self._kernel32.GetProcessIoCounters(
            self._handle, ctypes.byref(io_counters)
        ):
            self._read = max(self._read, int(io_counters.ReadTransferCount))
            self._write = max(self._write, int(io_counters.WriteTransferCount))

    def finalize(self):
        return

    def close(self):
        if self._handle and self._kernel32:
            self._kernel32.CloseHandle(self._handle)
        self._handle = None

    def usage(self):
        return {
            "peak_memory_bytes": self._peak,
            "io_read_bytes": self._read,
            "io_write_bytes": self._write,
            "sampling_mode": self._mode,
        }


def _read_proc_memory(pid):
    high_water = None
    rss = None
    try:
        path = f"/proc/{pid}/status"
        with open(path, "r", encoding="utf-8", errors="replace") as stream:
            for line in stream:
                if line.startswith("VmHWM:"):
                    parts = line.split()
                    if len(parts) >= 2:
                        high_water = int(parts[1]) * 1024
                elif line.startswith("VmRSS:"):
                    parts = line.split()
                    if len(parts) >= 2:
                        rss = int(parts[1]) * 1024
    except (OSError, ValueError):
        return None
    return high_water if high_water is not None else rss


def _read_proc_io(pid):
    values = {}
    try:
        path = f"/proc/{pid}/io"
        with open(path, "r", encoding="utf-8", errors="replace") as stream:
            for line in stream:
                key, separator, raw = line.partition(":")
                if not separator:
                    continue
                try:
                    values[key.strip()] = int(raw.strip())
                except ValueError:
                    continue
    except OSError:
        return None
    read_bytes = values.get("rchar", values.get("read_bytes"))
    write_bytes = values.get("wchar", values.get("write_bytes"))
    if read_bytes is None and write_bytes is None:
        return None
    return (int(read_bytes or 0), int(write_bytes or 0))


def _maxrss_bytes(value):
    if sys.platform == "darwin":
        return int(value)
    return int(value) * 1024


class _UnixSampler:
    """Samples /proc when available and falls back to child rusage."""

    def __init__(self, pid, before_usage):
        self._pid = pid
        self._before = before_usage
        self._peak = 0
        self._read = 0
        self._write = 0
        self._saw_proc = False
        self._mode = "proc"

    def sample(self):
        memory = _read_proc_memory(self._pid)
        if memory is not None:
            self._peak = max(self._peak, memory)
            self._saw_proc = True
        io_values = _read_proc_io(self._pid)
        if io_values is not None:
            self._read = max(self._read, io_values[0])
            self._write = max(self._write, io_values[1])
            self._saw_proc = True

    def finalize(self):
        if self._saw_proc:
            return
        self._mode = "resource" if resource is not None else "unavailable"
        if resource is None:
            return
        try:
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
        except OSError:
            return
        self._peak = max(self._peak, _maxrss_bytes(after.ru_maxrss))
        if self._before is None:
            return
        read_blocks = max(0, after.ru_inblock - self._before.ru_inblock)
        write_blocks = max(0, after.ru_oublock - self._before.ru_oublock)
        self._read = max(self._read, read_blocks * 512)
        self._write = max(self._write, write_blocks * 512)

    def close(self):
        return

    def usage(self):
        return {
            "peak_memory_bytes": self._peak,
            "io_read_bytes": self._read,
            "io_write_bytes": self._write,
            "sampling_mode": self._mode,
        }


def _child_usage():
    if resource is None or os.name == "nt":
        return None
    try:
        return resource.getrusage(resource.RUSAGE_CHILDREN)
    except OSError:
        return None


def _make_sampler(pid, before_usage):
    if os.name == "nt":
        return _WindowsSampler(pid)
    return _UnixSampler(pid, before_usage)


def _run_monitored(arguments, environment):
    before = None if os.name == "nt" else _child_usage()
    process = subprocess.Popen(
        arguments,
        env=environment,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    sampler = _make_sampler(process.pid, before)
    try:
        while process.poll() is None:
            sampler.sample()
            time.sleep(0.002)
        sampler.sample()
        sampler.finalize()
        stdout, stderr = process.communicate()
    finally:
        sampler.close()
        if process.poll() is None:
            process.kill()
            process.communicate()
    return process.returncode, stdout, stderr, sampler.usage()


def _parse_result(stdout, stderr, role, case, series):
    for line in stdout.splitlines():
        if not line.startswith(RESULT_PREFIX):
            continue
        try:
            return json.loads(line[len(RESULT_PREFIX) :])
        except json.JSONDecodeError as error:
            raise RuntimeError(
                f"{role} {case} series {series}: invalid result JSON: {error}"
            ) from error
    raise RuntimeError(
        f"{role} {case} series {series}: missing result line; "
        f"stderr tail: {stderr[-1000:]}; stdout tail: {stdout[-1000:]}"
    )


def _run_binary(binary, case, series, role):
    environment = os.environ.copy()
    environment[OPT_IN_ENV] = "1"
    environment[CASE_ENV] = case
    environment[SERIES_ENV] = str(series)
    arguments = [
        os.path.abspath(binary),
        RESULT_PREFIX_LINE,
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ]
    code, stdout, stderr, usage = _run_monitored(arguments, environment)
    # libtest prefixes stdout with the test name in single-thread mode.
    stdout = stdout.replace("test m23_bench ... " + RESULT_PREFIX, RESULT_PREFIX)
    has_result = any(
        line.startswith(RESULT_PREFIX) for line in stdout.splitlines()
    )
    payload = (
        _parse_result(stdout, stderr, role, case, series) if has_result else None
    )
    if code != 0:
        losses = int(payload.get("terminal_losses", 0)) if payload else 0
        if payload is None or losses == 0:
            raise RuntimeError(
                f"{role} {case} series {series}: test executable exited {code}; "
                f"stderr tail: {stderr[-2000:]}"
            )
    if payload is None:
        payload = _parse_result(stdout, stderr, role, case, series)
    samples = payload.get("samples_ms")
    if not isinstance(samples, list) or len(samples) != REPETITIONS:
        raise RuntimeError(
            f"{role} {case} series {series}: expected {REPETITIONS} samples, "
            f"got {samples!r}"
        )
    if payload.get("warmup_runs") != WARMUP_RUNS:
        raise RuntimeError(
            f"{role} {case} series {series}: expected {WARMUP_RUNS} warmup run"
        )
    if payload.get("repetitions") != REPETITIONS:
        raise RuntimeError(
            f"{role} {case} series {series}: unexpected repetition metadata"
        )
    return {"rust": payload, "process": usage}


def _run_benchmark(base_binary, candidate_binary):
    measurements = {}
    for series in SERIES:
        for case in CASES:
            order = [("base", base_binary), ("candidate", candidate_binary)]
            if series == SERIES[-1]:
                order.reverse()
            for role, binary in order:
                measurements[(series, role, case)] = _run_binary(
                    binary, case, series, role
                )
    return measurements


def _percentile(samples, percent):
    if not samples:
        raise ValueError("percentile requires at least one sample")
    ordered = sorted(float(value) for value in samples)
    if len(ordered) == 1:
        return ordered[0]
    position = (percent / 100.0) * (len(ordered) - 1)
    lower = int(math.floor(position))
    upper = int(math.ceil(position))
    if lower == upper:
        return ordered[lower]
    fraction = position - lower
    return ordered[lower] + (ordered[upper] - ordered[lower]) * fraction


def _summarize(entry):
    samples = entry["rust"]["samples_ms"]
    low = min(samples)
    high = max(samples)
    p50 = _percentile(samples, 50)
    p95 = _percentile(samples, 95)
    dispersion = ((high - low) / p50 * 100.0) if p50 > 0 else 0.0
    process = entry["process"]
    return {
        "p50": p50,
        "p95": p95,
        "min": low,
        "max": high,
        "dispersion_pct": dispersion,
        "peak_memory_bytes": int(process["peak_memory_bytes"]),
        "io_read_bytes": int(process["io_read_bytes"]),
        "io_write_bytes": int(process["io_write_bytes"]),
        "sampling_mode": process["sampling_mode"],
    }


def _relative_delta(candidate, base):
    if base <= 0:
        return 0.0
    return (candidate - base) / base * 100.0


def _series_rows(lines, measurements, series):
    header = (
        f"{'case':<16} {'role':<9} {'p50':>9} {'p95':>9} {'min':>9} "
        f"{'max':>9} {'disp%':>7} {'memMiB':>9} {'ioRKiB':>10} "
        f"{'ioWKiB':>10} {'term(e/o/l)':>14}"
    )
    lines.append(header)
    for case in CASES:
        for role in ("base", "candidate"):
            summary = _summarize(measurements[(series, role, case)])
            rust = measurements[(series, role, case)]["rust"]
            term = (
                f"{rust.get('terminal_expected')}/"
                f"{rust.get('terminal_observed')}/"
                f"{rust.get('terminal_losses')}"
            )
            lines.append(
                f"{case:<16} {role:<9} {summary['p50']:>9.3f} "
                f"{summary['p95']:>9.3f} {summary['min']:>9.3f} "
                f"{summary['max']:>9.3f} {summary['dispersion_pct']:>7.2f} "
                f"{summary['peak_memory_bytes'] / (1024 * 1024):>9.2f} "
                f"{summary['io_read_bytes'] / 1024:>10.1f} "
                f"{summary['io_write_bytes'] / 1024:>10.1f} {term:>14}"
            )


def _delta_rows(lines, measurements, series, flags):
    lines.append("")
    lines.append(
        f"--- Series {series}: candidate vs base "
        "(positive delta = candidate slower) ---"
    )
    lines.append(f"{'case':<16} {'p50 delta%':>11} {'p95 delta%':>11} {'status':>16}")
    for case in CASES:
        base = _summarize(measurements[(series, "base", case)])
        candidate = _summarize(measurements[(series, "candidate", case)])
        p50_delta = _relative_delta(candidate["p50"], base["p50"])
        p95_delta = _relative_delta(candidate["p95"], base["p95"])
        p50_flag = p50_delta > REGRESSION_PERCENT
        p95_flag = p95_delta > REGRESSION_PERCENT
        flags[(series, case)] = (p50_flag, p95_flag)
        tags = []
        if p50_flag:
            tags.append("p50>15%")
        if p95_flag:
            tags.append("p95>15%")
        status = ", ".join(tags) if tags else "ok"
        lines.append(
            f"{case:<16} {p50_delta:>11.2f} {p95_delta:>11.2f} {status:>16}"
        )


def _print_report(measurements):
    sampling_modes = sorted(
        {
            measurements[(series, role, case)]["process"]["sampling_mode"]
            for series in SERIES
            for role in ("base", "candidate")
            for case in CASES
        }
    )
    lines = [
        "M23-T3 benchmark report (offline FakeBackend; 1 warmup + 10 repetitions "
        "per series)",
        "Times in ms; memory in MiB; I/O in KiB. Process peak memory and I/O cover "
        "warmup plus measured runs.",
        "Dispersion = (max - min) / p50 * 100. Cancellation cases report "
        "stop-to-terminal latency as p50/p95.",
        "Terminal columns are expected/observed/losses summed or constant per run.",
        f"Process sampling mode(s): {', '.join(sampling_modes)}",
    ]
    flags = {}
    total_losses = 0
    for series in SERIES:
        lines.append("")
        lines.append(f"=== Series {series} ===")
        _series_rows(lines, measurements, series)
        _delta_rows(lines, measurements, series, flags)
    for series in SERIES:
        for case in CASES:
            rust = measurements[(series, "base", case)]["rust"]
            candidate = measurements[(series, "candidate", case)]["rust"]
            total_losses += int(rust.get("terminal_losses", 0))
            total_losses += int(candidate.get("terminal_losses", 0))
    repeated = []
    for case in CASES:
        p50_repeated = all(flags[(series, case)][0] for series in SERIES)
        p95_repeated = all(flags[(series, case)][1] for series in SERIES)
        if p50_repeated or p95_repeated:
            metrics = []
            if p50_repeated:
                metrics.append("p50")
            if p95_repeated:
                metrics.append("p95")
            repeated.append(f"{case} ({'/'.join(metrics)})")
    lines.append("")
    lines.append("=== Summary ===")
    lines.append(f"Terminal event losses (all runs): {total_losses}")
    if repeated:
        lines.append(
            "Repeated candidate regression >15% in both series: " + ", ".join(repeated)
        )
        lines.append("Action: investigate the repeated regressions before accepting.")
    else:
        lines.append("Repeated candidate regression >15% in both series: none")
    return "\n".join(lines), total_losses, repeated


def _configure_utf8_stdio():
    for stream in (sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            reconfigure(encoding="utf-8", errors="replace")


def main(argv=None):
    _configure_utf8_stdio()
    parser = argparse.ArgumentParser(
        description=(
            "Run the opt-in M23 benchmark on two precompiled m23_bench test "
            "executables and compare base vs candidate."
        ),
        epilog=(
            "Each binary runs warmup + 10 repetitions for each case in two "
            "series. Exit status is non-zero on terminal event loss or a repeated "
            "candidate regression above 15% in both series."
        ),
    )
    parser.add_argument("base", help="precompiled v2 baseline m23_bench test executable")
    parser.add_argument("candidate", help="precompiled candidate m23_bench test executable")
    args = parser.parse_args(argv)
    for label, path in (("base", args.base), ("candidate", args.candidate)):
        if not os.path.isfile(path):
            parser.error(f"{label} executable does not exist")
    measurements = _run_benchmark(args.base, args.candidate)
    report, losses, repeated = _print_report(measurements)
    print(report)
    return 1 if losses or repeated else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, ValueError) as error:
        print(f"bench-v3: error: {error}", file=sys.stderr)
        sys.exit(1)
