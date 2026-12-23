"""Read the actual Readline buffer after Tab with Bash's default word breaks."""

import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import time

Path("demo.bash").write_text(sys.stdin.read())
master, slave = pty.openpty()
child = subprocess.Popen(
    ["bash", "--noprofile", "--norc", "-i"],
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env=dict(os.environ, HISTFILE=os.devnull, INPUTRC=os.devnull, PS1="", TERM="dumb"),
)
os.close(slave)


def read_until(marker):
    end = time.monotonic() + 10
    data = b""
    while time.monotonic() < end:
        ready, _, _ = select.select([master], [], [], max(0, end - time.monotonic()))
        if ready:
            data += os.read(master, 65536)
            if marker in data:
                return data
    raise AssertionError(f"Bash did not report {marker!r}: {data!r}")


try:
    setup = r"""source demo.bash; capture() { printf '\nBUFFER=%s\nDONE\n' "$READLINE_LINE"; }; bind -x '"\C-x\C-a":capture'; echo READY"""
    os.write(master, (setup + "\n").encode())
    read_until(b"READY\r\n")
    os.write(master, sys.argv[1].encode() + b"\t\x18\x01")
    data = read_until(b"\nDONE\r\n")
    print(data.split(b"\nBUFFER=")[-1].split(b"\r\n")[0].decode())
finally:
    os.write(master, b"\x15exit\n")
    try:
        child.wait(timeout=3)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait()
    os.close(master)
