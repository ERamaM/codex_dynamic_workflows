"""Offline negative and isolation tests for accept-package-v3.py."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest.mock
import warnings
import zipfile

SCRIPTS = Path(__file__).resolve().parent
SCRIPT = SCRIPTS / "accept-package-v3.py"
PAYLOAD = (
    "LEEME.md",
    "install.cmd",
    "install.sh",
    "bin/windows-x86_64/codex-wf.exe",
    "bin/linux-x86_64/codex-wf",
)


def load_module():
    spec = importlib.util.spec_from_file_location("accept_package_v3", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def fixture_payload():
    return {name: ("fixture " + name).encode("utf-8") for name in PAYLOAD}


def checksum_text(payload, commit, *, header=None, zero=False):
    lines = [header if header is not None else f"# source-commit: {commit}"]
    for name, data in payload.items():
        digest = "0" * 64 if zero else hashlib.sha256(data).hexdigest()
        lines.append(f"{digest}  {name}")
    return "\n".join(lines) + "\n"


def entry(name, data, mode=0o644):
    info = zipfile.ZipInfo(name, date_time=(2024, 1, 1, 0, 0, 0))
    info.filename = name  # Preserve hostile separators even on Windows.
    info.create_system = 3
    info.external_attr = (mode & 0xFFFF) << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    return info, data


def package_entries(
    payload,
    commit,
    *,
    version="0.1.0",
    root=None,
    sums_bytes=None,
    extra=(),
    omit=(),
    modes=None,
    rename=None,
):
    root = f"codex-wf-{version}" if root is None else root
    entries = []
    for name, data in payload.items():
        if name in omit:
            continue
        target = rename.get(name, name) if rename else name
        mode = 0o755 if name == "install.sh" or name.startswith("bin/") else 0o644
        if modes and name in modes:
            mode = modes[name]
        entries.append(entry(f"{root}/{target}", data, mode))
    if sums_bytes is None:
        sums_bytes = checksum_text(payload, commit).encode("utf-8")
    if sums_bytes is not False:
        entries.append(entry(f"{root}/SHA256SUMS", sums_bytes, 0o644))
    entries.extend(extra)
    return entries


def write_zip(path, entries):
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            for info, data in entries:
                archive.writestr(info, data)
    return path


def digest_file(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


class PackageFixture(unittest.TestCase):
    def setUp(self):
        self._temp = tempfile.TemporaryDirectory(prefix="accept-test-")
        self.addCleanup(self._temp.cleanup)
        self.root = Path(self._temp.name)
        self.module = load_module()
        self.commit = "a" * 40

    def make(self, *, payload=None, entries=None, name="package.zip", commit=None):
        commit = commit or self.commit
        payload = fixture_payload() if payload is None else payload
        path = self.root / name
        if entries is None:
            entries = package_entries(payload, commit)
        write_zip(path, entries)
        return path, digest_file(path), payload

    def assert_rejected(self, path, sha, commit=None, contains=None):
        with self.assertRaises(self.module.PackageError) as caught:
            self.module.verify_package(path, sha, commit or self.commit)
        if contains:
            self.assertIn(contains, str(caught.exception))
        return caught.exception


class VerificationTests(PackageFixture):
    def test_rejects_embedded_build_paths_even_with_valid_digests(self):
        for name, prefix in [(PAYLOAD[-2], "Z:/Users/"), (PAYLOAD[-1], "/home/")]:
            for encoding in ("utf-8", "utf-16le"):
                with self.subTest(name=name, encoding=encoding):
                    payload = fixture_payload()
                    private = prefix + "synthetic-builder/.cargo/registry/src/lib.rs"
                    if name.endswith(".exe"):
                        private = private.replace("/", chr(92))
                    payload[name] += private.encode(encoding)
                    path, sha, _ = self.make(payload=payload)
                    error = self.assert_rejected(path, sha, contains="build path")
                    self.assertNotIn("synthetic-builder", str(error))

    def test_valid_package_verifies(self):
        path, sha, payload = self.make()
        verified = self.module.verify_package(path, sha.upper(), self.commit)
        self.assertEqual(verified.version, "0.1.0")
        self.assertEqual(verified.commit.lower(), self.commit)
        self.assertEqual(verified.files, payload)
        self.assertTrue(verified.sums.endswith(b"\n"))

    def test_rejects_wrong_external_sha256(self):
        path, _, _ = self.make()
        self.assert_rejected(path, "0" * 64, contains="SHA-256 mismatch")

    def test_validates_sha_and_commit_formats(self):
        path, sha, _ = self.make()
        self.assert_rejected(path, "abc", contains="sha256")
        self.assert_rejected(path, sha, "xyz", contains="commit")
        self.assert_rejected(path, sha, "a" * 41, contains="commit")

    def test_rejects_commit_mismatch_even_when_archive_consistent(self):
        path, sha, _ = self.make()
        self.assert_rejected(path, sha, "b" * 40, contains="commit")

    def test_rejects_wrong_internal_checksum(self):
        payload = fixture_payload()
        bad = checksum_text(payload, self.commit, zero=True).encode("utf-8")
        path, sha, _ = self.make(
            payload=payload, entries=package_entries(payload, self.commit, sums_bytes=bad)
        )
        self.assert_rejected(path, sha, contains="checksum")

    def test_rejects_bad_sums_header_and_count(self):
        payload = fixture_payload()
        cases = [
            (checksum_text(payload, self.commit, header="# wrong").encode(), "source commit"),
            (b"\xff\xfe", "UTF-8"),
            (
                (checksum_text(payload, self.commit).replace("\n", "\n\n", 1)).encode(),
                "line",
            ),
        ]
        for index, (sums, text) in enumerate(cases):
            with self.subTest(text=text):
                path, sha, _ = self.make(
                    name=f"bad-{index}.zip",
                    payload=payload,
                    entries=package_entries(payload, self.commit, sums_bytes=sums),
                )
                self.assert_rejected(path, sha, contains=text)

    def test_rejects_missing_and_unexpected_checksum_lines(self):
        payload = fixture_payload()
        missing = checksum_text(payload, self.commit).splitlines()
        missing.pop()
        extra = checksum_text(payload, self.commit) + f"{'0' * 64}  extra.txt\n"
        duplicate = checksum_text(payload, self.commit) + (
            f"{hashlib.sha256(payload['LEEME.md']).hexdigest()}  LEEME.md\n"
        )
        for index, (text, expected) in enumerate(
            ((missing, "missing payload"), (extra, "unexpected"), (duplicate, "duplicate"))
        ):
            with self.subTest(expected=expected):
                sums = ("\n".join(text) + "\n").encode() if isinstance(text, list) else text.encode()
                path, sha, _ = self.make(
                    name=f"lines-{index}.zip",
                    payload=payload,
                    entries=package_entries(payload, self.commit, sums_bytes=sums),
                )
                self.assert_rejected(path, sha, contains=expected)

    def test_rejects_extra_file_and_missing_sums(self):
        payload = fixture_payload()
        extra = [entry("codex-wf-0.1.0/extra.txt", b"x", 0o644)]
        path, sha, _ = self.make(
            name="extra.zip",
            entries=package_entries(payload, self.commit, extra=extra),
        )
        self.assert_rejected(path, sha, contains="entry count")

        path, sha, _ = self.make(
            name="nosums.zip",
            entries=package_entries(payload, self.commit, sums_bytes=False),
        )
        self.assert_rejected(path, sha, contains="entry count")

    def test_rejects_mixed_roots_and_invalid_version(self):
        payload = fixture_payload()
        mixed = package_entries(payload, self.commit)
        mixed[0] = entry("codex-wf-other/LEEME.md", payload["LEEME.md"], 0o644)
        path, sha, _ = self.make(name="mixed.zip", entries=mixed)
        self.assert_rejected(path, sha, contains="mixed package roots")

        path, sha, _ = self.make(
            name="badroot.zip",
            payload=payload,
            entries=package_entries(payload, self.commit, root="codex-wf-bad"),
        )
        self.assert_rejected(path, sha, contains="version")

    def test_rejects_traversal_backslash_and_duplicates(self):
        payload = fixture_payload()
        traversal = package_entries(
            payload,
            self.commit,
            omit=("LEEME.md",),
            extra=[entry("codex-wf-0.1.0/../escape", payload["LEEME.md"], 0o644)],
        )
        path, sha, _ = self.make(name="traversal.zip", entries=traversal)
        self.assert_rejected(path, sha, contains="path")

        backslash = package_entries(
            payload,
            self.commit,
            omit=("LEEME.md",),
            extra=[entry("codex-wf-0.1.0\\LEEME.md", payload["LEEME.md"], 0o644)],
        )
        path, sha, _ = self.make(name="backslash.zip", entries=backslash)
        self.assert_rejected(path, sha, contains="path")

        duplicates = package_entries(payload, self.commit, omit=("install.cmd",))
        duplicates.append(entry("codex-wf-0.1.0/LEEME.md", payload["LEEME.md"], 0o644))
        path, sha, _ = self.make(name="duplicate.zip", entries=duplicates)
        self.assert_rejected(path, sha, contains="duplicate")

    def test_rejects_links_and_directories(self):
        payload = fixture_payload()
        for index, mode, name in (
            (0, stat.S_IFLNK | 0o777, "link"),
            (1, stat.S_IFDIR | 0o755, "directory"),
        ):
            with self.subTest(name=name):
                entries = package_entries(payload, self.commit, modes={"LEEME.md": mode})
                path, sha, _ = self.make(name=f"{name}.zip", entries=entries)
                self.assert_rejected(path, sha, contains="directory/link")

    def test_rejects_corrupt_zip_only_after_external_hash(self):
        path = self.root / "corrupt.zip"
        path.write_bytes(b"not a zip archive")
        sha = digest_file(path)
        self.assert_rejected(path, "0" * 64, contains="SHA-256 mismatch")
        self.assert_rejected(path, sha, contains="ZIP")

    def test_rejects_missing_package_without_leaking_path(self):
        error = self.assert_rejected(self.root / "missing.zip", "0" * 64)
        self.assertNotIn(str(self.root), str(error))


class ExtractionTests(PackageFixture):
    def test_extracts_only_verified_payload_with_modes(self):
        path, sha, payload = self.make()
        verified = self.module.verify_package(path, sha, self.commit)
        destination = self.root / "extract"
        extracted = self.module.extract_package(verified, destination)
        self.assertEqual(extracted.name, "codex-wf-0.1.0")
        for name, data in payload.items():
            self.assertEqual((extracted / name).read_bytes(), data)
        self.assertTrue((extracted / "SHA256SUMS").is_file())
        if os.name != "nt":
            self.assertTrue(os.access(extracted / "install.sh", os.X_OK))
            self.assertTrue(os.access(extracted / "bin/linux-x86_64/codex-wf", os.X_OK))
            self.assertFalse(
                os.access(extracted / "bin/windows-x86_64/codex-wf.exe", os.X_OK)
            )

    def test_invalid_package_never_creates_extraction_or_runs_commands(self):
        path, sha, _ = self.make()
        with unittest.mock.patch.object(self.module, "extract_package") as extract, unittest.mock.patch.object(
            self.module, "run_command"
        ) as runner, unittest.mock.patch.object(self.module, "create_fake_codex") as fake:
            result = self.module.accept_package(path, "0" * 64, self.commit, None)
        extract.assert_not_called()
        runner.assert_not_called()
        fake.assert_not_called()
        self.assertFalse(result["passed"])
        self.assertIn("SHA-256", result["error"])


class IsolationTests(PackageFixture):
    def test_environment_overrides_all_homes_and_temp_cwd(self):
        fake = self.root / "fake-codex"
        fake.write_text("fixture", encoding="utf-8")
        with unittest.mock.patch.dict(
            os.environ,
            {
                "CODEX_HOME": "parent-codex-home-canary",
                "CODEX_WF_HOME": "parent-state-canary",
                "HOME": "parent-home-canary",
                "USERPROFILE": "parent-profile-canary",
                "ACCEPT_PACKAGE_CANARY": "must-not-leak",
            },
        ):
            env, cwd = self.module.prepare_isolated_environment(self.root / "isolated", fake)
        self.assertTrue(cwd.is_dir())
        for key in (
            "CODEX_HOME",
            "CODEX_WF_HOME",
            "HOME",
            "USERPROFILE",
            "TMP",
            "TEMP",
            "TMPDIR",
            "APPDATA",
            "LOCALAPPDATA",
        ):
            value = Path(env[key])
            self.assertTrue(value.is_relative_to(self.root), (key, value))
            self.assertTrue(value.is_dir(), (key, value))
        self.assertEqual(Path(env["CODEX_WF_CODEX"]), fake)
        self.assertNotIn("ACCEPT_PACKAGE_CANARY", env)
        for canary in ("parent-codex-home-canary", "parent-state-canary"):
            self.assertNotIn(canary, json.dumps(env))

    @unittest.skipIf(os.name == "nt", "POSIX-generated offline shim")
    def test_generated_fake_codex_answers_version_and_mcp_add(self):
        root = self.root / "fake-root"
        root.mkdir()
        codex = self.module.create_fake_codex(root)
        home = self.root / "admin-home"
        home.mkdir()
        env = {"CODEX_HOME": str(home), "PATH": os.environ.get("PATH", "")}
        version = subprocess.run(
            [str(codex), "--version"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=env,
            check=False,
        )
        self.assertEqual(version.returncode, 0)
        self.assertEqual(version.stdout.strip(), "codex-cli 0.167.0")
        command = str(self.root / "binary with spaces")
        added = subprocess.run(
            [str(codex), "mcp", "add", "codex-wf", "--", command, "mcp"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            env=env,
            check=False,
        )
        self.assertEqual(added.returncode, 0, added.stderr)
        config = (home / "config.toml").read_text(encoding="utf-8")
        self.assertIn("[mcp_servers.codex-wf]", config)
        self.assertIn('args = ["mcp"]', config)


class FakeCommandRunner:
    def __init__(self, *, status=(0, "{}", ""), uninstall_removes=True):
        self.module = load_module()
        self.calls = []
        self.status = status
        self.uninstall_removes = uninstall_removes

    def result(self, code=0, out="{}", err=""):
        return self.module.CommandResult(code, out, err)

    def __call__(self, command, cwd, env, timeout=120):
        if not Path(cwd).is_dir() or not all(Path(env[key]).is_dir() for key in ("HOME", "USERPROFILE", "CODEX_HOME", "CODEX_WF_HOME", "TMP")):
            raise AssertionError("isolated directories must exist during execution")
        self.calls.append((list(command), Path(cwd), dict(env)))
        subcommand = command[1] if len(command) > 1 else ""
        state = Path(env["CODEX_WF_HOME"])
        home = Path(env["CODEX_HOME"])
        installed = state / "bin" / Path(command[0]).name
        if subcommand == "install":
            installed.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(command[0], installed)
            if os.name != "nt":
                installed.chmod(0o755)
            home.mkdir(parents=True, exist_ok=True)
            (home / "config.toml").write_text("[mcp_servers.codex-wf]\n", encoding="utf-8")
            (state / "install.json").write_text("{}\n", encoding="utf-8")
            return self.result()
        if subcommand == "status":
            code, out, err = self.status
            return self.result(code, out, err)
        if subcommand == "uninstall":
            if self.uninstall_removes:
                installed.unlink(missing_ok=True)
                (state / "install.json").unlink(missing_ok=True)
                (home / "config.toml").unlink(missing_ok=True)
            return self.result()
        return self.result(2)


class FlowTests(PackageFixture):
    def codex_double(self):
        path = self.root / "offline-codex-double"
        path.write_text("fixture", encoding="utf-8")
        if os.name != "nt":
            path.chmod(0o700)
        return path

    def test_accept_runs_install_status_uninstall_in_isolated_homes(self):
        path, sha, _ = self.make()
        runner = FakeCommandRunner()
        with unittest.mock.patch.object(self.module, "run_command", side_effect=runner):
            result = self.module.accept_package(path, sha, self.commit, str(self.codex_double()))
        self.assertTrue(result["passed"])
        self.assertEqual(result["packageSha256"], sha)
        self.assertEqual(result["sourceCommit"], self.commit)
        self.assertEqual(result["version"], "0.1.0")
        self.assertEqual(
            [call[0][1:] for call in runner.calls],
            [["install"], ["status"], ["uninstall"]],
        )
        for _, cwd, env in runner.calls:
            self.assertFalse(cwd.exists())
            self.assertEqual(env["CODEX_WF_CODEX"], str(self.codex_double().resolve()))
            for key in ("HOME", "USERPROFILE", "CODEX_HOME", "CODEX_WF_HOME", "TMP"):
                self.assertFalse(Path(env[key]).exists())
                self.assertNotEqual(str(Path(env[key])), str(self.root))

    def test_status_empty_run_state_is_accepted(self):
        path, sha, _ = self.make()
        runner = FakeCommandRunner(status=(1, "", "error: no runs found\n"))
        with unittest.mock.patch.object(self.module, "run_command", side_effect=runner):
            result = self.module.accept_package(path, sha, self.commit, str(self.codex_double()))
        self.assertTrue(result["passed"])

    def test_install_and_uninstall_failures_are_rejected(self):
        path, sha, _ = self.make()
        runner = FakeCommandRunner(status=(1, "", "unexpected failure\n"))
        with unittest.mock.patch.object(self.module, "run_command", side_effect=runner):
            result = self.module.accept_package(path, sha, self.commit, str(self.codex_double()))
        self.assertFalse(result["passed"])
        self.assertIn("status", result["error"])

        path2, sha2, _ = self.make(name="package2.zip")
        runner = FakeCommandRunner(uninstall_removes=False)
        with unittest.mock.patch.object(self.module, "run_command", side_effect=runner):
            result = self.module.accept_package(path2, sha2, self.commit, str(self.codex_double()))
        self.assertFalse(result["passed"])
        self.assertIn("uninstall", result["error"])

    def test_cli_failure_is_minimal_json_and_does_not_install(self):
        path, _, _ = self.make()
        output = io.StringIO()
        with unittest.mock.patch.object(self.module, "run_command") as runner, contextlib.redirect_stdout(
            output
        ):
            code = self.module.main(
                ["--package", str(path), "--sha256", "0" * 64, "--commit", self.commit]
            )
        runner.assert_not_called()
        self.assertEqual(code, 1)
        payload = json.loads(output.getvalue())
        self.assertFalse(payload["passed"])
        self.assertIn("SHA-256 mismatch", payload["error"])
        self.assertNotIn(str(self.root), output.getvalue())

    def test_help_and_required_arguments(self):
        help_result = subprocess.run(
            [sys.executable, str(SCRIPT), "--help"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        self.assertIn("--sha256", help_result.stdout)
        self.assertIn("--commit", help_result.stdout)
        path, _, _ = self.make()
        missing = subprocess.run(
            [sys.executable, str(SCRIPT), str(path)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        self.assertNotEqual(missing.returncode, 0)
        self.assertIn("--sha256", missing.stderr)
        self.assertIn("--commit", missing.stderr)
        no_package = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--sha256",
                "0" * 64,
                "--commit",
                self.commit,
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        self.assertNotEqual(no_package.returncode, 0)

    @unittest.skipIf(os.name == "nt", "POSIX fake host executable fixture")
    def test_end_to_end_subprocess_with_fake_host_binary(self):
        helper = self.root / "fake_host.py"
        helper.write_text(
            "\n".join(
                [
                    "import os",
                    "import pathlib",
                    "import shutil",
                    "import sys",
                    "host = pathlib.Path(sys.argv[1])",
                    "command = sys.argv[2] if len(sys.argv) > 2 else ''",
                    "state = pathlib.Path(os.environ['CODEX_WF_HOME'])",
                    "home = pathlib.Path(os.environ['CODEX_HOME'])",
                    "installed = state / 'bin' / 'codex-wf'",
                    "if command == 'install':",
                    "    installed.parent.mkdir(parents=True, exist_ok=True)",
                    "    shutil.copyfile(host, installed)",
                    "    installed.chmod(0o755)",
                    "    home.mkdir(parents=True, exist_ok=True)",
                    "    (home / 'config.toml').write_text('[mcp_servers.codex-wf]\\n', encoding='utf-8')",
                    "    (state / 'install.json').write_text('{}\\n', encoding='utf-8')",
                    "    print('{\"changed\":true}')",
                    "elif command == 'status':",
                    "    print('{\"runs\":[]}')",
                    "elif command == 'uninstall':",
                    "    installed.unlink(missing_ok=True)",
                    "    (state / 'install.json').unlink(missing_ok=True)",
                    "    (home / 'config.toml').unlink(missing_ok=True)",
                    "    print('{\"changed\":true}')",
                    "else:",
                    "    raise SystemExit(2)",
                ]
            )
            + "\n",
            encoding="utf-8",
        )
        host = (
            "#!/bin/sh\n"
            f"exec {shlex.quote(sys.executable)} {shlex.quote(str(helper))} "
            '"$0" "$@"\n'
        ).encode("utf-8")
        payload = fixture_payload()
        payload["bin/linux-x86_64/codex-wf"] = host
        path, sha, _ = self.make(payload=payload)
        result = subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--package",
                str(path),
                "--sha256",
                sha,
                "--commit",
                self.commit,
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        report = json.loads(result.stdout)
        self.assertTrue(report["passed"], report)
        self.assertTrue(report["checks"]["install"])
        self.assertTrue(report["checks"]["status"])
        self.assertTrue(report["checks"]["uninstall"])


if __name__ == "__main__":
    unittest.main()
