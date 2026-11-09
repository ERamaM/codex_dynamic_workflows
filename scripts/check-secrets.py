"""Scan publication inputs and reachable history without printing secret values."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def scan(binary, mode, source, config, output, extra=()):
    command = [binary, mode, str(source), '--config', str(config), '--redact=100',
               '--ignore-gitleaks-allow', '--no-banner', '--no-color',
               '--report-format=json', '--report-path', str(output), *extra]
    result = subprocess.run(command, cwd=ROOT, capture_output=True)
    if result.returncode not in (0, 1) or not output.exists():
        raise RuntimeError('Gitleaks failed; scanner output withheld to protect secrets')
    findings = json.loads(output.read_text(encoding='utf-8'))
    if bool(findings) != (result.returncode == 1):
        raise RuntimeError('Gitleaks status and report disagree')
    return findings


def self_test(binary, config, temporary):
    fixtures = [
        'crates/codex-wf/tests/fixtures/m7-linux-hardkill/journal.jsonl',
        'crates/codex-wf/tests/fixtures/m7-linux-hardkill/events.jsonl',
        'crates/wf-tui/tests/fixtures/legacy-real-events.jsonl',
    ]
    source = temporary / 'canaries'
    source.mkdir()
    for name in fixtures:
        destination = source / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, destination)
    report = temporary / 'self-test.json'
    if scan(binary, 'dir', source, config, report):
        raise RuntimeError('Known non-secret AgentKey fixtures must pass')
    # New high-entropy values inside a fixture must still be detected.
    canary = hashlib.sha256(b'codex-wf synthetic scanner regression only').hexdigest()
    path = source / fixtures[0]
    with path.open('a', encoding='utf-8') as stream:
        stream.write(json.dumps({'api_key': canary}) + '\n')
    if not scan(binary, 'dir', source, config, report):
        raise RuntimeError('A newly added credential in a fixture was hidden')
    shutil.copyfile(ROOT / fixtures[0], path)
    # An allowed value must remain detectable outside its exact fixture path.
    row = json.loads((ROOT / fixtures[0]).read_text(encoding='utf-8').splitlines()[1])
    (source / 'other.json').write_text(json.dumps({'key': row['key']}), encoding='utf-8')
    if not scan(binary, 'dir', source, config, report):
        raise RuntimeError('Fixture exception leaked into an unrelated path')
    print('Secret-rule regressions: 3 passed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--gitleaks', default='gitleaks', help='Gitleaks 8.30.1 executable')
    parser.add_argument('--self-test', action='store_true', help='Only test the narrow fixture exceptions')
    args = parser.parse_args()
    binary = shutil.which(args.gitleaks)
    if binary is None:
        raise RuntimeError('Gitleaks 8.30.1 is required')
    config = ROOT / '.gitleaks.toml'
    with tempfile.TemporaryDirectory(prefix='codex-wf-secret-audit-') as directory:
        temporary = Path(directory)
        self_test(binary, config, temporary)
        if args.self_test:
            return 0
        raw = subprocess.check_output(['git', 'ls-files', '-co', '--exclude-standard', '-z'], cwd=ROOT)
        names = sorted(set(filter(None, raw.decode('utf-8').split('\0'))))
        snapshot = temporary / 'publication'
        snapshot.mkdir()
        for name in names:
            source = ROOT / name
            if source.is_symlink() or source.resolve() != source.absolute() or not source.is_file():
                raise RuntimeError('Publication input is linked or not a regular file: ' + name)
            target = snapshot / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        failed = False
        for label, mode, source, extra in [
            ('reachable-history', 'git', ROOT, ['--log-opts=--all --full-history']),
            ('working-tree', 'dir', snapshot, []),
        ]:
            findings = scan(binary, mode, source, config, temporary / (label + '.json'), extra)
            print(f'{label}: {len(findings)} findings')
            for finding in findings:
                file = finding['File'].replace(str(snapshot).replace('\\', '/') + '/', '')
                print(json.dumps({'rule': finding['RuleID'], 'file': file,
                                  'line': finding['StartLine'], 'commit': finding.get('Commit', '')}))
            failed |= bool(findings)
        print(f'Publication inputs scanned: {len(names)}; ignored/local state excluded')
        return int(failed)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f'Secret scan error: {error}', file=sys.stderr)
        sys.exit(2)
