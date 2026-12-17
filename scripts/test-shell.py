"""Offline tests for the terminal relay. No real CLI, home, or network."""
import runpy
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

relay = runpy.run_path(str(Path(__file__).resolve().parents[1] / "crates/wf-codex/src/shell.py"))


class Keys(unittest.TestCase):
    def collect(self, *chunks):
        parser = relay["Keys"]()
        result = []
        for chunk in chunks:
            result.extend(parser.feed(chunk))
        result.extend(parser.flush())
        return result

    def test_hotkey(self):
        for key in (b"\033[19~", b"\x1d"):
            for n in range(len(key)+1):
                self.assertEqual(self.collect(key[:n], key[n:]), [None])

    def test_paste_is_not_a_command(self):
        data = b"\033[200~text\033[19~\x1d\033[201~"
        for n in range(len(data)):
            self.assertEqual(b"".join(self.collect(data[:n], data[n:])), data)

    def test_unrelated_input_is_preserved(self):
        data = "¡Hola!\x1b[A\x03\x1b[18~\x1b".encode()
        self.assertEqual(b"".join(self.collect(*(bytes([c]) for c in data))), data)


@unittest.skipUnless(sys.platform == "linux" and sys.version_info >= (3, 11), "Linux PTY")
class Terminal(unittest.TestCase):
    def test_return_to_draft(self):
        import pty
        import select
        import termios

        with tempfile.TemporaryDirectory() as tmp:
            viewer = Path(tmp) / "viewer"
            viewer.write_text('#!/bin/sh\necho "PANEL $*"\n', encoding="ascii")
            viewer.chmod(0o700)
            master, slave = pty.openpty()
            self.addCleanup(os.close, master)
            self.addCleanup(os.close, slave)
            termios.tcsetwinsize(slave, (30, 100))
            before = termios.tcgetattr(slave)
            fake = 'print("READY",flush=True); print("ANSWER="+input(),flush=True)'
            args = [sys.executable, "-I", "-u", relay["__file__"], str(viewer),
                    sys.executable, "-c", fake]

            def read_until(marker):
                data = b""
                deadline = time.monotonic() + 5
                while marker not in data:
                    timeout = max(0, deadline - time.monotonic())
                    self.assertTrue(select.select([master], [], [], timeout)[0], data)
                    data += os.read(master, 16384)

            with subprocess.Popen(args, stdin=slave, stdout=slave, stderr=slave) as proc:
                try:
                    read_until(b"READY")
                    os.write(master, b"draft\033[19~")
                    read_until(b"PANEL watch --project")
                    os.write(master, b"xyz\r")
                    read_until(b"ANSWER=draftxyz")
                    self.assertEqual(proc.wait(5), 0)
                    self.assertEqual(termios.tcgetattr(slave), before)
                finally:
                    if proc.poll() is None:
                        proc.kill()


if __name__ == "__main__":
    unittest.main()
