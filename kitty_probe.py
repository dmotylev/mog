#!/usr/bin/env python3
"""Probe terminal features needed for mixed-size Markdown rendering.

  kitty_probe.py auto     query replies and cursor checks (pass/fail)
  kitty_probe.py visual   draw images inline; inspect, scroll, select
  kitty_probe.py resize   report cell metrics on change and redraw; q quits

auto proves what the terminal *reports*, not what it paints; use visual for that.
"""
import argparse, base64, fcntl, os, re, select, signal, struct
import sys, termios, time, tty, zlib
from contextlib import contextmanager

# First row/column diacritics in kitty's placeholder table.
DIA = [chr(int(x, 16)) for x in (
    "305 30D 30E 310 312 33D 33E 33F 346 34A 34B 34C 350 351 352 357 35B "
    "363 364 365 366 367 368 369 36A 36B 36C 36D 36E 36F").split()]
IMG = 0x2A5C71  # fits in 24-bit foreground color
DA = re.compile(rb"\x1b\[\?[0-9;]*c")


def out(s):
    data = s.encode()
    while data:
        data = data[os.write(1, data):]


@contextmanager
def raw():
    old = termios.tcgetattr(0)
    tty.setcbreak(0)
    try:
        yield
    finally:
        termios.tcsetattr(0, termios.TCSAFLUSH, old)


def ask(s, timeout=2.0):
    """Send s plus DA1; return replies preceding DA1, or None on timeout."""
    out(s + "\x1b[c")
    buf, end = b"", time.monotonic() + timeout
    while (left := end - time.monotonic()) > 0:
        if not select.select([0], [], [], left)[0]:
            break
        chunk = os.read(0, 4096)
        if not chunk:
            break
        buf += chunk
        if m := DA.search(buf):
            return buf[:m.start()]
    return None


def cursor(prefix=""):
    m = re.search(rb"\x1b\[(\d+);(\d+)R", ask(prefix + "\x1b[6n") or b"")
    return (int(m[1]), int(m[2])) if m else None


def winsize():
    return struct.unpack("HHHH", fcntl.ioctl(1, termios.TIOCGWINSZ, b"\0" * 8))


def cell_size():
    """(width, height, source) in pixels."""
    m = re.search(rb"\x1b\[6;(\d+);(\d+)t", ask("\x1b[16t") or b"")
    if m and int(m[1]) and int(m[2]):
        return int(m[2]), int(m[1]), "CSI 16t"
    rows, cols, w, h = winsize()
    if rows and cols and w and h:
        return w // cols, h // rows, "TIOCGWINSZ"
    return None


def pattern(w, h):
    """Red border, 1px checker left half, transparent right half + diagonal."""
    px = bytearray()
    for y in range(h):
        for x in range(w):
            if x < 2 or y < 2 or x >= w - 2 or y >= h - 2:
                px += b"\xff\x40\x40\xff"
            elif x < w // 2:
                v = 255 if (x + y) % 2 else 0
                px += bytes((v, v, v, 255))
            elif abs((x - w // 2) * h - y * (w - w // 2)) < h * 2:
                px += b"\x40\xc0\xff\xff"
            else:
                px += b"\0\0\0\0"
    return bytes(px)


def send(i, w, h, control):
    data = base64.b64encode(zlib.compress(pattern(w, h))).decode()
    parts = [data[n:n + 4096] for n in range(0, len(data), 4096)]
    s = ""
    for n, p in enumerate(parts):
        more = int(n < len(parts) - 1)
        head = f"{control},i={i},f=32,o=z,s={w},v={h},m={more}" if n == 0 else f"m={more}"
        s += f"\x1b_G{head};{p}\x1b\\"
    return s


def delete(*ids):
    return "".join(f"\x1b_Ga=d,d=I,i={i},q=2\x1b\\" for i in ids)


def placeholders(i, cols, rows):
    rgb = f"{i >> 16 & 255};{i >> 8 & 255};{i & 255}"
    return ["\x1b[38;2;" + rgb + "m" + "".join(
        "\U0010EEEE" + DIA[r] + DIA[c] for c in range(cols)) + "\x1b[39m"
        for r in range(rows)]


def auto():
    failed = 0

    def check(name, ok, detail):
        nonlocal failed
        failed += not ok
        results.append(f"{'PASS' if ok else 'FAIL'}  {name:34} {detail}")

    results = []
    out("\x1b[?1049h\x1b[2J\x1b[H")
    try:
        cs = cell_size()
        check("cell size via CSI 16t", bool(cs and cs[2] == "CSI 16t"), cs)
        ws = winsize()
        check("TIOCGWINSZ pixel fields", all(ws[2:]), f"rows,cols,w,h={ws}")
        for n in (10, 11):
            r = ask(f"\x1b]{n};?\x1b\\")
            check(f"OSC {n} color query", bool(r and b"rgb" in r), r)
        cw, ch = cs[:2] if cs else (8, 16)
        r = ask(send(IMG, cw * 8, ch * 2, "a=t"))
        check("transmit RGBA+zlib", bool(r and b";OK" in r), r)
        for label, args in (("direct placement", "p=1,c=8,r=2,C=1"),
                            ("placement below text (z=-1)", "p=2,c=8,r=2,C=1,z=-1"),
                            ("virtual placement (U=1)", "p=3,U=1,c=8,r=2")):
            out("\x1b[H")
            r = ask(f"\x1b_Ga=p,i={IMG},{args}\x1b\\")
            check(label, bool(r and b";OK" in r), r)
        a = cursor("\x1b[5;3H")
        b = cursor(f"\x1b_Ga=p,i={IMG},p=4,c=8,r=2,C=1,q=2\x1b\\")
        check("C=1 leaves cursor alone", bool(a) and a == b, f"{a} -> {b}")
        a = cursor("\x1b[8;1H")
        b = cursor(placeholders(IMG, 8, 2)[0])
        check("placeholder = 1 column each", bool(a and b) and b == (a[0], a[1] + 8), f"{a} -> {b}")
        a = cursor("\x1b[11;1H")
        b = cursor("\x1b]66;s=2;X\x07")
        check("OSC 66 s=2 advances 2", bool(a and b) and b == (a[0], a[1] + 2), f"{a} -> {b}")
        a = cursor("\x1b[12;1H")
        b = cursor("\x1b]66;w=2; \x07")
        check("OSC 66 w=2 advances 2", bool(a and b) and b == (a[0], a[1] + 2), f"{a} -> {b}")
    finally:
        out(delete(IMG) + "\x1b[?1049l")
    print("\n".join(results))
    return int(failed > 0)


def visual():
    cs = cell_size()
    if not cs:
        sys.exit("no cell pixel size available")
    cw, ch = cs[:2]
    cols, rows = 20, 3
    w, h = cw * cols, ch * rows
    print("Each image: full red border, even checker, transparent right half.\n")
    print("1. Direct placement (should scroll with this line)")
    out(send(IMG + 1, w, h, f"a=T,q=2,c={cols},r={rows},C=1"))
    print("\n" * rows)
    print("2. Unicode placeholders, indented, text on both sides")
    out(send(IMG + 2, w, h, f"a=T,U=1,q=2,c={cols},r={rows}"))
    for line in placeholders(IMG + 2, cols, rows):
        out("  left|" + line + "|right\n")
    print("\n3. Image above real text: try selecting, copying, searching")
    out(send(IMG + 3, w, h, f"a=T,q=2,c={cols},r={rows},C=1"))
    print("HIDDEN HEADING TEXT" + "\n" * rows)
    print("4. Image below real text (z=-1): text should be visible")
    out(send(IMG + 4, w, h, f"a=T,q=2,c={cols},r={rows},C=1,z=-1"))
    print("VISIBLE HEADING TEXT" + "\n" * rows)
    print("5. Same image at 2x cells: should be upscaled, blurrier than 1")
    out(f"\x1b_Ga=p,q=2,i={IMG + 1},p=9,c={cols * 2},r={rows * 2},C=1\x1b\\")
    print("\n" * (rows * 2))
    return 0


def resize():
    dirty = True

    def mark(*_):
        nonlocal dirty
        dirty = True

    signal.signal(signal.SIGWINCH, mark)
    out("\x1b[?1049h")
    last, history = None, []
    try:
        while True:
            # Also poll: a font change that keeps the grid may not signal.
            signalled, dirty = dirty, False
            now = (winsize(), cell_size())
            if now != last:
                history.append(f"{'signal' if signalled else 'poll'}: winsize={now[0]} cell={now[1]}")
                last = now
                out(delete(IMG) + "\x1b[2J\x1b[HResize the pane, change font size; q quits.\r\n")
                out("\r\n".join(history[-6:]) + "\r\n\r\n")
                if now[1]:
                    cw, ch = now[1][:2]
                    out(send(IMG, cw * 20, ch * 3, "a=T,q=2,c=20,r=3,C=1"))
            if select.select([0], [], [], 0.5)[0] and b"q" in os.read(0, 100):
                return 0
    except KeyboardInterrupt:
        return 0
    finally:
        out(delete(IMG) + "\x1b[?1049l")
        print("\n".join(history))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("mode", nargs="?", default="auto", choices=("auto", "visual", "resize"))
    mode = p.parse_args().mode
    if not (os.isatty(0) and os.isatty(1)):
        sys.exit("run this in a terminal, without redirection")
    with raw():
        return {"auto": auto, "visual": visual, "resize": resize}[mode]()


if __name__ == "__main__":
    # Line-ordered mixing of print() and os.write().
    sys.stdout.reconfigure(write_through=True, line_buffering=True)
    sys.exit(main())
