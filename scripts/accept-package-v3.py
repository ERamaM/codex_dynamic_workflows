"""Accept a codex-wf ZIP in isolated temporary homes without Codex or network."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import stat
import subprocess
import sys
import tempfile
import zipfile

FILES = (
    "LEEME.md",
    "install.cmd",
    "install.sh",
    "bin/windows-x86_64/codex-wf.exe",
    "bin/linux-x86_64/codex-wf",
)
MAX_FILE = 128 * 1024 * 1024
MAX_TOTAL = 256 * 1024 * 1024
COMMIT_RE = re.compile(r"^[0-9a-fA-F]{40}$|^[0-9a-fA-F]{64}$")
SHA_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
FAKE_CODEX_CODE = """\
import json
import os
from pathlib import Path
import sys

args = sys.argv[1:]
if args == ["--version"]:
    print("codex-cli 0.167.0")
    raise SystemExit(0)
if (
    len(args) == 6
    and args[:4] == ["mcp", "add", "codex-wf", "--"]
    and args[5] == "mcp"
):
    home = Path(os.environ["CODEX_HOME"])
    home.mkdir(parents=True, exist_ok=True)
    text = (
        "[mcp_servers.codex-wf]\\n"
        "command = " + json.dumps(args[4]) + "\\n"
        'args = ["mcp"]\\n'
    )
    (home / "config.toml").write_text(text, encoding="utf-8", newline="\\n")
    raise SystemExit(0)
raise SystemExit(1)
"""


class PackageError(Exception):
    """Expected verification, archive, isolation or command failure."""


class VerifiedPackage:
    def __init__(self, version, commit, files, sums):
        self.version = version
        self.commit = commit
        self.files = files
        self.sums = sums


class CommandResult:
    def __init__(self, returncode, stdout, stderr):
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def validate_expected(sha256_text, commit_text):
    if not isinstance(sha256_text, str) or not SHA_RE.fullmatch(sha256_text):
        raise PackageError("sha256 must be 64 hexadecimal characters")
    if not isinstance(commit_text, str) or not COMMIT_RE.fullmatch(commit_text):
        raise PackageError("commit must be 40 or 64 hexadecimal characters")
    return sha256_text.lower(), commit_text.lower()


def read_package_bytes(path):
    try:
        size = path.stat().st_size
        if size > MAX_TOTAL:
            raise PackageError("package exceeds 256 MiB")
        with path.open("rb") as stream:
            data = stream.read(MAX_TOTAL + 1)
    except PackageError:
        raise
    except OSError as error:
        raise PackageError("package file unavailable") from error
    if len(data) > MAX_TOTAL:
        raise PackageError("package exceeds 256 MiB")
    return data


def validate_entry_name(info, roots):
    name = info.orig_filename
    if name != info.filename:
        raise PackageError('normalized package path')
    if not isinstance(name, str) or "\x00" in name or "\\" in name or ":" in name:
        raise PackageError("invalid package path")
    if name.startswith("/") or any(ord(char) < 0x20 for char in name):
        raise PackageError("invalid package path")
    if "/" not in name:
        raise PackageError("invalid package path")
    folder, relative = name.split("/", 1)
    if not folder or not relative or ".." in relative.split("/"):
        raise PackageError("invalid package path")
    if any(part in ("", ".") for part in relative.split("/")):
        raise PackageError("invalid package path")
    if roots is not None and folder != roots:
        raise PackageError("mixed package roots")
    if relative != "SHA256SUMS" and relative not in FILES:
        raise PackageError("unexpected package path")
    return folder, relative


def validate_entry_metadata(info):
    if info.is_dir() or info.flag_bits & 0x1:
        raise PackageError("directory/link/oversized package entry")
    mode = info.external_attr >> 16
    if mode:
        kind = stat.S_IFMT(mode)
        if kind and kind != stat.S_IFREG:
            raise PackageError("directory/link/oversized package entry")
    if info.file_size > MAX_FILE:
        raise PackageError("directory/link/oversized package entry")


def read_archive_entries(data):
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
    except (zipfile.BadZipFile, ValueError, OSError) as error:
        raise PackageError("invalid ZIP archive") from error
    with archive:
        infos = archive.infolist()
        if len(infos) != len(FILES) + 1:
            raise PackageError("unexpected package entry count")
        files = {}
        sums = None
        root = None
        total = 0
        for info in infos:
            folder, name = validate_entry_name(info, root)
            root = folder
            validate_entry_metadata(info)
            try:
                with archive.open(info) as stream:
                    content = stream.read(MAX_FILE + 1)
            except (zipfile.BadZipFile, RuntimeError, OSError, EOFError, NotImplementedError) as error:
                raise PackageError("corrupt package entry") from error
            length = len(content)
            total += length
            if length > MAX_FILE or total > MAX_TOTAL:
                raise PackageError("uncompressed package exceeds bounds")
            if name == "SHA256SUMS":
                if sums is not None:
                    raise PackageError("duplicate checksums")
                sums = content
            elif name in files:
                raise PackageError("duplicate package file")
            else:
                files[name] = content
        if root is None:
            raise PackageError("empty package")
        version = root[len("codex-wf-") :] if root.startswith("codex-wf-") else ""
        if not SEMVER_RE.fullmatch(version):
            raise PackageError("invalid package version")
        if sums is None:
            raise PackageError("SHA256SUMS missing")
        if set(files) != set(FILES) or len(files) != len(FILES):
            raise PackageError("package must contain exactly the five approved payload files")
    return version, files, sums


def verify_checksums(sums, files, expected_commit):
    try:
        text = sums.decode("utf-8")
    except UnicodeDecodeError as error:
        raise PackageError("SHA256SUMS is not valid UTF-8") from error
    lines = text.splitlines()
    if not lines or not lines[0].startswith("# source-commit: "):
        raise PackageError("missing source commit in SHA256SUMS")
    commit = lines[0][len("# source-commit: ") :]
    if not COMMIT_RE.fullmatch(commit):
        raise PackageError("missing source commit in SHA256SUMS")
    if commit.lower() != expected_commit:
        raise PackageError("source commit mismatch")
    checked = set()
    for line in lines[1:]:
        if "  " not in line:
            raise PackageError("invalid checksum line")
        digest, name = line.split("  ", 1)
        if name not in files:
            raise PackageError("checksum references unexpected file")
        if not SHA_RE.fullmatch(digest) or digest != sha256_bytes(files[name]):
            raise PackageError(f"checksum mismatch or duplicate for {name}")
        if name in checked:
            raise PackageError(f"checksum mismatch or duplicate for {name}")
        checked.add(name)
    if len(checked) != len(FILES):
        raise PackageError("missing payload checksum")
    return commit


def verify_package(path, expected_sha256, expected_commit):
    sha256_text, commit_text = validate_expected(expected_sha256, expected_commit)
    path = Path(path)
    data = read_package_bytes(path)
    if sha256_bytes(data) != sha256_text:
        raise PackageError("SHA-256 mismatch")
    version, files, sums = read_archive_entries(data)
    commit = verify_checksums(sums, files, commit_text)
    for name in FILES:
        if name.startswith("bin/"):
            # Also catch UTF-16LE paths and a foreign builder's home directory.
            content = files[name].replace(b"\0", b"").replace(b"\\", b"/").lower()
            if re.search(rb"/(?:home|users)/[^/\r\n]{1,255}/\.(?:cargo|rustup|cache)/", content):
                raise PackageError("private build path in executable")
    return VerifiedPackage(version, commit, files, sums)


def chmod_for(name):
    return 0o755 if name in ("install.sh", "bin/linux-x86_64/codex-wf") else 0o644


def extract_package(verified, destination_parent):
    root = Path(destination_parent) / f"codex-wf-{verified.version}"
    root.mkdir(parents=True)
    for name, data in verified.files.items():
        target = root.joinpath(*name.split("/"))
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as stream:
            stream.write(data)
        if os.name != "nt":
            target.chmod(chmod_for(name))
    sums = root / "SHA256SUMS"
    with sums.open("xb") as stream:
        stream.write(verified.sums)
    if os.name != "nt":
        sums.chmod(0o644)
    return root


def prepare_isolated_environment(root, codex):
    root = Path(root)
    dirs = {
        "home": root / "home",
        "codex_home": root / "codex-home",
        "state": root / "state",
        "tmp": root,
        "cwd": root / "cwd",
        "appdata": root / "home" / "AppData" / "Roaming",
        "localappdata": root / "home" / "AppData" / "Local",
    }
    for directory in dirs.values():
        directory.mkdir(parents=True, exist_ok=True)
    (dirs["state"] / ".m23-test-home").touch(exist_ok=False)
    env = {
        "HOME": str(dirs["home"]),
        "USERPROFILE": str(dirs["home"]),
        "CODEX_HOME": str(dirs["codex_home"]),
        "CODEX_WF_HOME": str(dirs["state"]),
        "TMP": str(dirs["tmp"]),
        "TEMP": str(dirs["tmp"]),
        "TMPDIR": str(dirs["tmp"]),
        "APPDATA": str(dirs["appdata"]),
        "LOCALAPPDATA": str(dirs["localappdata"]),
        "XDG_CONFIG_HOME": str(dirs["home"] / ".config"),
        "XDG_DATA_HOME": str(dirs["home"] / ".local" / "share"),
        "XDG_STATE_HOME": str(dirs["home"] / ".local" / "state"),
        "XDG_CACHE_HOME": str(dirs["home"] / ".cache"),
        "CODEX_WF_CODEX": str(Path(codex)),
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
    }
    for key in ("SystemRoot", "WINDIR", "COMSPEC", "SystemDrive"):
        value = os.environ.get(key)
        if value:
            env[key] = value
    if os.name == "nt":
        system_root = env.get("SystemRoot") or os.environ.get("SystemRoot")
        if system_root:
            env["PATH"] = os.pathsep.join(
                [os.path.join(system_root, "System32"), system_root]
            )
    else:
        env["PATH"] = "/usr/bin:/bin"
    return env, dirs["cwd"]


def create_fake_codex(root):
    if os.name == "nt":
        raise PackageError("--codex executable is required on Windows")
    tools = Path(root) / "tools"
    tools.mkdir(parents=True, exist_ok=True)
    path = tools / "codex"
    quoted_python = shlex.quote(sys.executable)
    quoted_code = shlex.quote(FAKE_CODEX_CODE)
    path.write_text(
        f"#!/bin/sh\nexec {quoted_python} -c {quoted_code} \"$@\"\n",
        encoding="ascii",
        newline="\n",
    )
    path.chmod(0o755)
    return path


def validate_codex_double(path):
    command = Path(path).resolve()
    if not command.is_file():
        raise PackageError("offline Codex test double not found")
    if os.name != "nt" and not os.access(command, os.X_OK):
        raise PackageError("offline Codex test double is not executable")
    return command


def host_binary_relative():
    if os.name == "nt":
        return "bin/windows-x86_64/codex-wf.exe"
    if sys.platform.startswith("linux"):
        return "bin/linux-x86_64/codex-wf"
    raise PackageError("unsupported host platform")


def run_command(command, cwd, env, timeout=180):
    try:
        completed = subprocess.run(
            command,
            cwd=str(cwd),
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise PackageError("command failed to start or timed out") from error
    return CommandResult(completed.returncode, completed.stdout, completed.stderr)


def installed_binary_path(state_root):
    name = "codex-wf.exe" if os.name == "nt" else "codex-wf"
    return Path(state_root) / "bin" / name


def verify_installed_file(installed, extracted_host):
    if not installed.is_file() or installed.is_symlink():
        raise PackageError("install did not create the platform binary")
    if sha256_bytes(installed.read_bytes()) != sha256_bytes(extracted_host.read_bytes()):
        raise PackageError("installed binary checksum mismatch")


def check_install(extracted, env, cwd):
    relative = host_binary_relative()
    host = extracted / relative
    if not host.is_file():
        raise PackageError("packaged host binary missing")
    result = run_command([str(host), "install"], cwd, env)
    if result.returncode != 0:
        raise PackageError(f"install failed with exit code {result.returncode}")
    installed = installed_binary_path(env["CODEX_WF_HOME"])
    verify_installed_file(installed, host)
    if not (Path(env["CODEX_WF_HOME"]) / "install.json").is_file():
        raise PackageError("install did not write its manifest")
    return installed


def check_status(installed, env, cwd):
    result = run_command([str(installed), "status"], cwd, env)
    if result.returncode == 0:
        return
    combined = (result.stdout + result.stderr).lower()
    if result.returncode == 1 and combined.strip() == "error: no runs found":
        return
    raise PackageError(f"status failed with exit code {result.returncode}")


def check_uninstall(installed, extracted_host, env, cwd):
    result = run_command([str(extracted_host), "uninstall"], cwd, env)
    if result.returncode != 0:
        raise PackageError(f"uninstall failed with exit code {result.returncode}")
    if installed.exists():
        raise PackageError("uninstall left the installed binary")
    if (Path(env["CODEX_WF_HOME"]) / "install.json").exists():
        raise PackageError("uninstall left the installation manifest")
    if (Path(env["CODEX_HOME"]) / "config.toml").exists():
        raise PackageError("uninstall left the MCP configuration")
    if not extracted_host.is_file():
        raise PackageError("uninstall removed the extracted package")


def accept_package(package, expected_sha256, expected_commit, codex_path=None):
    try:
        verified = verify_package(package, expected_sha256, expected_commit)
        with tempfile.TemporaryDirectory(prefix="codex-wf-accept-") as temp_root:
            root = Path(temp_root)
            if codex_path is None:
                codex = create_fake_codex(root)
            else:
                codex = validate_codex_double(codex_path)
            env, cwd = prepare_isolated_environment(root / "isolated", codex)
            extracted = extract_package(verified, root / "extracted")
            installed = check_install(extracted, env, cwd)
            check_status(installed, env, cwd)
            relative = host_binary_relative()
            check_uninstall(installed, extracted / relative, env, cwd)
        return {
            "passed": True,
            "packageSha256": expected_sha256.lower(),
            "sourceCommit": verified.commit,
            "version": verified.version,
            "platform": "windows" if os.name == "nt" else "linux",
            "checks": {
                "sha256": True,
                "checksums": True,
                "extract": True,
                "install": True,
                "status": True,
                "uninstall": True,
            },
        }
    except PackageError as error:
        return {"passed": False, "error": str(error)}
    except OSError:
        return {"passed": False, "error": "filesystem operation failed"}


def build_parser():
    parser = argparse.ArgumentParser(
        description=(
            "Accept a codex-wf ZIP produced by cargo xtask package using trusted "
            "external --sha256 and --commit values, isolated temporary homes, "
            "and offline install/status/uninstall checks."
        )
    )
    parser.add_argument("package", nargs="?", metavar="ZIP", help="package ZIP path")
    parser.add_argument(
        "--package",
        "--zip",
        dest="package_option",
        metavar="ZIP",
        help="package ZIP path (alternative to positional ZIP)",
    )
    parser.add_argument(
        "--sha256",
        required=True,
        help="trusted external SHA-256 of the ZIP (64 hexadecimal characters)",
    )
    parser.add_argument(
        "--commit",
        required=True,
        help="trusted source commit (40 or 64 hexadecimal characters)",
    )
    parser.add_argument(
        "--codex",
        metavar="PATH",
        help=(
            "offline Codex test double executable that answers --version and "
            "mcp add; required on Windows, generated as a shim on POSIX"
        ),
    )
    return parser


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.package and args.package_option:
        parser.error("package ZIP given twice")
    package = args.package_option or args.package
    if not package:
        parser.error("a package ZIP path is required")
    result = accept_package(package, args.sha256, args.commit, args.codex)
    print(json.dumps(result, separators=(",", ":")))
    return 0 if result.get("passed") else 1


if __name__ == "__main__":
    raise SystemExit(main())
