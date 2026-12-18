"""Interactive terminal relay embedded in codex-wf. Never persist PTY traffic."""
import contextlib
import os
import queue
import subprocess
import sys
import threading
import time


class Keys:
    """Only intercept F8 and Ctrl+] outside bracketed paste."""
    START, END = b"\x1b[200~", b"\x1b[201~"
    HOT = (b"\x1b[19~", b"\x1d")

    def __init__(self):
        self.pending = b""
        self.pasting = False

    def feed(self, chunk):
        plain = bytearray()
        for byte in chunk:
            self.pending += bytes([byte])
            while self.pending:
                marker = self.END if self.pasting else self.START
                if self.pending == marker:
                    plain.extend(marker)
                    self.pasting = not self.pasting
                    self.pending = b""
                elif not self.pasting and self.pending in self.HOT:
                    if plain:
                        yield bytes(plain)
                        plain.clear()
                    self.pending = b""
                    yield None
                elif marker.startswith(self.pending) or (
                        not self.pasting and any(k.startswith(self.pending) for k in self.HOT)):
                    break
                else:
                    plain.append(self.pending[0])
                    self.pending = self.pending[1:]
        if plain:
            yield bytes(plain)

    def flush(self):
        if self.pending:
            data, self.pending = self.pending, b""
            yield data


@contextlib.contextmanager
def raw_console():
    if os.name != "nt":
        import termios
        import tty
        mode = termios.tcgetattr(0)
        try:
            tty.setraw(0, termios.TCSANOW)
            yield (lambda: os.read(0, 4096), lambda: tty.setraw(0, termios.TCSANOW),
                   lambda: termios.tcsetattr(0, termios.TCSANOW, mode))
        finally:
            termios.tcsetattr(0, termios.TCSANOW, mode)
        return
    import ctypes as c
    import msvcrt
    kernel = c.WinDLL("kernel32", use_last_error=True)
    stdin, stdout = (c.c_void_p(msvcrt.get_osfhandle(fd)) for fd in (0, 1))
    original_in, original_out = c.c_uint(), c.c_uint()

    def check(ok):
        if not ok:
            raise c.WinError(c.get_last_error())

    def read_keys():
        buf, count = c.create_unicode_buffer(4096), c.c_uint()
        check(kernel.ReadConsoleW(stdin, buf, len(buf), c.byref(count), None))
        return buf[:count.value].encode("utf-8", "replace")

    check(kernel.GetConsoleMode(stdin, c.byref(original_in)))
    check(kernel.GetConsoleMode(stdout, c.byref(original_out)))
    def enable():
        # VT input and extended flags, no line editing, echo or QuickEdit.
        check(kernel.SetConsoleMode(stdin, 0x280))
        check(kernel.SetConsoleMode(stdout, original_out.value | 0x5))

    def restore():
        kernel.SetConsoleMode(stdin, original_in)
        kernel.SetConsoleMode(stdout, original_out)

    try:
        enable()
        yield read_keys, enable, restore
    finally:
        restore()


class WindowsChild:
    def __init__(self, argv, size):
        try:
            from winpty import PTY, Backend, WinptyError
        except ImportError as exc:
            raise SystemExit("Install pywinpty in the shell environment first.") from exc
        self.error = WinptyError
        self.pty = PTY(size.columns, size.lines, backend=Backend.ConPTY)
        self.pty.spawn(argv[0], cmdline=" " + subprocess.list2cmdline(argv[1:]), cwd=os.getcwd())

    def read(self):
        try:
            return self.pty.read(blocking=True).encode("utf8")
        except self.error as exc:
            raise EOFError from exc

    def write(self, data):
        self.pty.write(data.decode("utf8", "replace"))

    def resize(self, size):
        self.pty.set_size(size.columns, size.lines)

    def finish(self):
        if self.pty.isalive():
            with contextlib.suppress(OSError, RuntimeError, self.error):
                self.pty.cancel_io()
        return self.pty.get_exitstatus()


class UnixChild:
    def __init__(self, argv, size):
        import pty
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                self.set_size(0, size)
                os.execv(argv[0], argv)
            finally:
                os._exit(127)
        self.resize(size)

    @staticmethod
    def set_size(fd, size):
        import termios
        termios.tcsetwinsize(fd, (size.lines, size.columns))

    def resize(self, size):
        self.set_size(self.fd, size)

    def read(self):
        return os.read(self.fd, 16384)

    def write(self, data):
        while data:
            data = data[os.write(self.fd, data):]

    def finish(self):
        import signal
        os.close(self.fd)
        for sig in (signal.SIGHUP, signal.SIGTERM, signal.SIGKILL):
            for _ in range(20):
                pid, status = os.waitpid(self.pid, os.WNOHANG)
                if pid:
                    return os.waitstatus_to_exitcode(status)
                time.sleep(0.01)
            with contextlib.suppress(ProcessLookupError):
                os.kill(self.pid, sig)
        return os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])


def pump(read, inbox, gate=None):
    try:
        while True:
            if gate is not None:
                gate.wait()
                gate.clear()
            data = read()
            if not data:
                break
            inbox.put((gate is not None, data))
    except (OSError, EOFError, RuntimeError):
        return  # A closed reader signals EOF through the same sentinel.
    finally:
        inbox.put((False, b""))


def relay(viewer, child, size):
    # Stop reading user input while the viewer owns the terminal. The PTY
    # reader can queue a bounded amount of output before applying backpressure.
    inbox = queue.Queue(maxsize=128)
    gate = threading.Event()
    parser = Keys()
    last_input = 0.0
    with raw_console() as (read_keys, enable, restore):
        threading.Thread(target=pump, args=(child.read, inbox), daemon=True).start()
        threading.Thread(target=pump, args=(read_keys, inbox, gate), daemon=True).start()
        gate.set()
        while True:
            now = os.get_terminal_size()
            if now != size:
                child.resize(now)
                size = now
            if parser.pending and time.monotonic() - last_input > 0.12:
                for data in parser.flush():
                    child.write(data)
            try:
                keyboard, data = inbox.get(timeout=0.05)
            except queue.Empty:
                continue
            if not data:
                return
            if not keyboard:
                sys.stdout.buffer.write(data)
                sys.stdout.buffer.flush()
                continue
            last_input = time.monotonic()
            for item in parser.feed(data):
                if item is not None:
                    child.write(item)
                else:
                    # No shell expansion, no injected keystrokes or second window.
                    restore()
                    try:
                        subprocess.run([viewer, "watch", "--project"], check=False)
                    finally:
                        enable()
            gate.set()


def main(viewer, argv):
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise SystemExit("Interactive terminal required")
    size = os.get_terminal_size()
    print("Workflows: F8  |  q: return to Codex", flush=True)
    child = (WindowsChild if os.name == "nt" else UnixChild)(argv, size)
    try:
        relay(viewer, child, size)
    finally:
        result = child.finish()
    return result if result is not None else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], sys.argv[2:]))
