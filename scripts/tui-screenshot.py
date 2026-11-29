#!/usr/bin/env python3
"""Captures the fnirsi terminal UI as HTML for the README screenshot (docs/tui.png).

Runs the real binary in a pseudo-terminal against simulated devices, switches one output on,
steps its voltage so the history graph has a shape, and writes the final screen as HTML.

    cargo build --release -p fnirsi
    out=$(mktemp -d)
    uv run --with pyte==0.8.2 scripts/tui-screenshot.py target/release/fnirsi BENCH.nova "$out/tui.html"
    google-chrome --headless=new --hide-scrollbars --force-device-scale-factor=2 \\
        --window-size=1000,560 --screenshot="$out/raw.png" "file://$out/tui.html"
    convert "$out/raw.png" -trim +repage docs/tui.png

BENCH.nova lists two simulated devices, for example `logic` (serial "sim:logic", limits
5.5 V / 1 A) and `motor` (serial "sim:motor"). Nothing real is touched.
"""
import fcntl, html, os, pty, select, struct, subprocess, sys, termios, time
import pyte

binary, bench, out = sys.argv[1:4]
COLS, ROWS = 100, 30
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
env = dict(os.environ, TERM="xterm-256color", COLORTERM="truecolor")
proc = subprocess.Popen([binary, "--bench", bench, "tui", "--mcp", "127.0.0.1:8808"],
                        stdin=slave, stdout=slave, stderr=subprocess.DEVNULL, env=env, close_fds=True)
os.close(slave)
screen = pyte.Screen(COLS, ROWS); stream = pyte.ByteStream(screen)

def pump(seconds):
    end = time.time() + seconds
    while time.time() < end:
        if select.select([master], [], [], 0.05)[0]:
            try: stream.feed(os.read(master, 65536))
            except OSError: return

pump(2.5)
steps = [(b"v", 0.3), (b"3.3\r", 0.4), (b"o", 0.3), (b"y", 5.0),
         (b"v", 0.3), (b"4.2\r", 5.0), (b"v", 0.3), (b"5\r", 5.0), (b"v", 0.3), (b"1.8\r", 4.0),
         (b"v", 0.3), (b"3.3\r", 6.0)]
for keys, wait in steps:
    os.write(master, keys); pump(wait)
os.write(master, b"q"); pump(0.5)
proc.wait(timeout=5)

PALETTE = {"black": "#1e1e2e", "red": "#f38ba8", "green": "#a6e3a1", "brown": "#f9e2af", "yellow": "#f9e2af",
           "blue": "#89b4fa", "magenta": "#f5c2e7", "cyan": "#94e2d5", "white": "#cdd6f4",
           "brightblack": "#6c7086", "brightred": "#f38ba8", "brightgreen": "#a6e3a1", "brightyellow": "#f9e2af",
           "brightblue": "#89b4fa", "brightmagenta": "#f5c2e7", "brightcyan": "#94e2d5", "brightwhite": "#ffffff"}
FG, BG = "#cdd6f4", "#1e1e2e"
def color(name, default):
    if name == "default": return default
    if len(name) == 6 and all(c in "0123456789abcdef" for c in name.lower()): return "#" + name
    return PALETTE.get(name, default)

rows = []
for y in range(ROWS):
    line = screen.buffer[y]; cells = []
    for x in range(COLS):
        ch = line[x]
        fg, bg = color(ch.fg, FG), color(ch.bg, BG)
        if ch.reverse: fg, bg = bg, fg
        style = f"color:{fg};background:{bg};" + ("font-weight:bold;" if ch.bold else "") + ("text-decoration:underline;" if ch.underscore else "")
        cells.append(f'<span style="{style}">{html.escape(ch.data or " ")}</span>')
    rows.append("".join(cells))
page = f"""<!doctype html><meta charset="utf-8"><style>
body{{margin:0;background:{BG}}} pre{{margin:0;padding:18px 22px;font:15px/1.0 'DejaVu Sans Mono','Menlo',monospace;background:{BG};color:{FG};display:inline-block}}
</style><pre>{chr(10).join(rows)}</pre>"""
open(out, "w").write(page)
print("captured", COLS, "x", ROWS)
