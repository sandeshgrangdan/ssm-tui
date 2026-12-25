#!/usr/bin/env python3
# Records the demo GIF of ssm-tui from made-up data.
#
# What it needs
#   - Python 3 with Pillow (the PIL module; written and tried with Pillow 12)
#   - tmux (written and tried with tmux 3.6)
#   - the DejaVu fonts: DejaVuSansMono.ttf and DejaVuSansMono-Bold.ttf
#   - a built ssm-tui:  cargo build --release
#   Good to have: the font Noto Color Emoji, for the poodle in the filter box.
#   Without it a dot is drawn there.
#
# How to run it, from the top folder of the repository
#   python3 demo/record_demo.py                 writes docs/demo.gif
#   python3 demo/record_demo.py --out /tmp/try.gif --frames-dir /tmp/frames
#   python3 demo/record_demo.py --help          lists all options
#
# Where the data comes from
#   Every name and value in the picture comes from demo/mock_aws.py, a
#   stand-in for AWS that runs on this computer. This script starts it, then
#   starts ssm-tui in tmux. It builds the environment of both from nothing:
#   made-up keys, the address of the stand-in, and no profile or AWS file of
#   yours. So ssm-tui cannot reach real AWS, and no real secret can get into
#   the GIF.
#
# What it plays
#   The steps in demo/demo_scenario.py. Change that file to change the demo.
#   The line under the screen in the GIF (the key that was pressed, and what
#   it does) is not from ssm-tui: this script adds it, from that file.
#
# How it works
#   tmux knows the text and the colours of the screen, not a picture of it.
#   After every step the script waits until the screen stops changing, reads
#   it, and draws it with Pillow. At the end it writes all drawings as one GIF.
#   It needs no screen recorder and no other program.

from __future__ import annotations

import argparse
import bisect
import os
import re
import runpy
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unicodedata
from pathlib import Path
from typing import NamedTuple

try:
    from PIL import Image, ImageChops, ImageDraw, ImageFont
except ImportError:
    sys.exit("record_demo.py needs Pillow. Install it with: python3 -m pip install Pillow")

HERE = Path(__file__).resolve().parent
REPO = HERE.parent


class Fail(Exception):
    """A problem to tell the user about, in one message and without a traceback."""


# ----------------------------------------------------------------- the look
#
# A dark terminal in the colours of GitHub's dark page. The picture brings its
# own background, so it reads the same on the light and on the dark page. The
# thin line around it gives it an edge on the dark page, where the background
# is the same colour.

BACKGROUND = "#0d1117"
FOREGROUND = "#e6edf3"
CURSOR = "#e6edf3"
EDGE = "#30363d"
ANSI_COLOURS = (
    # black     red        green      yellow     blue       magenta    cyan       white
    "#010409", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
    # the same eight again, bright. The first one is "dark grey": ssm-tui
    # writes dates and other less important text in it, so it must be easy
    # to read on the background (contrast 6 to 1).
    "#8b949e", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#f0f6fc",
)
# Black is nearly the colour of the background: right for black letters on a
# coloured bar, but black letters on the background itself could not be
# seen. There they are drawn in this grey, the black of GitHub's own palette.
BLACK_ON_BACKGROUND = "#484f58"

DIM = 0.6  # how much of its colour dim text keeps
STRIKE = 120  # how much ink the line through crossed-out text gets: 255 is as much as the letters
SMOOTH = 1.6  # how the edges of letters are mixed: 1.0 is thinner, 2.2 is fatter
EMOJI_COLOURS = 24  # an emoji is drawn with at most this many colours
MOST_COLOURS = 255  # a GIF has 256; one is kept for "nothing changed here"


def hex_colour(text: str) -> tuple[int, int, int]:
    text = text.lstrip("#")
    return (int(text[0:2], 16), int(text[2:4], 16), int(text[4:6], 16))


def numbered_colour(number: int) -> tuple[int, int, int]:
    """One of the 256 colours that a terminal knows by number."""
    if number < 16:
        return hex_colour(ANSI_COLOURS[number])
    if number < 232:
        number -= 16
        steps = (0, 95, 135, 175, 215, 255)
        return (steps[number // 36], steps[number // 6 % 6], steps[number % 6])
    grey = 8 + 10 * (number - 232)
    return (grey, grey, grey)


def mix(paper: tuple, ink: tuple, part: float, curve: float = SMOOTH) -> tuple[int, int, int]:
    """The colour between `paper` (part 0) and `ink` (part 1)."""
    return tuple(
        round(255 * ((1 - part) * (p / 255) ** curve + part * (i / 255) ** curve) ** (1 / curve))
        for p, i in zip(paper, ink)
    )


# ------------------------------------------------- an environment with no AWS


def safe_environment(port: int, scratch: Path) -> dict[str, str]:
    """The whole environment of the stand-in, of tmux and of ssm-tui.

    It starts empty. Only PATH and the language come from your own
    environment, so a profile, real keys or a proxy cannot get through. The
    AWS files point at names that do not exist, and HOME is an empty folder,
    so nothing in ~/.aws is read either. Every AWS call goes to the stand-in.
    """
    language = os.environ.get("LC_ALL") or os.environ.get("LANG") or ""
    if "utf" not in language.lower():
        language = "C.UTF-8"
    return {
        "PATH": os.environ.get("PATH", os.defpath),
        "HOME": str(scratch / "home"),
        "LANG": language,
        "TERM": "xterm-256color",
        "AWS_ENDPOINT_URL": f"http://127.0.0.1:{port}",
        "AWS_ACCESS_KEY_ID": "testing",
        "AWS_SECRET_ACCESS_KEY": "testing",
        "AWS_SESSION_TOKEN": "testing",
        "AWS_REGION": "us-east-1",
        "AWS_DEFAULT_REGION": "us-east-1",
        "AWS_CONFIG_FILE": str(scratch / "no-config"),
        "AWS_SHARED_CREDENTIALS_FILE": str(scratch / "no-creds"),
        "AWS_EC2_METADATA_DISABLED": "true",
    }


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def last_lines(path: Path, count: int = 15) -> str:
    try:
        lines = path.read_text(errors="replace").splitlines()[-count:]
    except OSError:
        return ""
    return "\n".join("    " + line for line in lines)


def start_stand_in(script: Path, port: int, more: list[str], env: dict, scratch: Path) -> subprocess.Popen:
    """Starts the stand-in for AWS and waits until it answers on its port."""
    try:  # the port must be free now, so that the answer later comes from the stand-in
        with socket.socket() as probe:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            probe.bind(("127.0.0.1", port))
    except OSError:
        raise Fail(f"Port {port} is in use. Give another one with --port, or leave --port out.") from None
    log = scratch / "stand-in.log"
    with open(log, "wb") as output:
        process = subprocess.Popen(
            [sys.executable, str(script), "--port", str(port), *more],
            env=env,
            cwd=scratch,
            stdin=subprocess.DEVNULL,
            stdout=output,
            stderr=subprocess.STDOUT,
        )
    give_up = time.monotonic() + 20
    while time.monotonic() < give_up:
        if process.poll() is not None:
            raise Fail(f"The stand-in {script} stopped right away. It said:\n{last_lines(log)}")
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
        except OSError:
            time.sleep(0.1)
            continue
        if process.poll() is None:
            return process
    stop_process(process)
    raise Fail(f"The stand-in {script} did not answer on port {port}. It said:\n{last_lines(log)}")


def stop_process(process: subprocess.Popen | None) -> None:
    if process is None or process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


# --------------------------------------------------------------------- tmux

KEY_NAMES = {
    "esc": "Escape",
    "return": "Enter",
    "backspace": "BSpace",
    "delete": "DC",
    "del": "DC",
    "insert": "IC",
    "pgup": "PageUp",
    "pgdn": "PageDown",
    "shift-tab": "BTab",
}
_KEY = re.compile(
    r"(?:[CMS]-)*(?:Enter|Escape|Tab|BTab|Space|BSpace|Up|Down|Left|Right|Home|End"
    r"|PageUp|PageDown|DC|IC|F\d\d?|\S)"
)


def tmux_key(name: str) -> str:
    """The name tmux has for a key: `Esc` becomes `Escape`, `Ctrl-d` becomes `C-d`."""
    name = re.sub(r"(?i)\bctrl-", "C-", name)
    name = re.sub(r"(?i)\balt-", "M-", name)
    name = KEY_NAMES.get(name.lower(), name)
    if not _KEY.fullmatch(name):
        raise Fail(
            f"`{name}` is not a key that tmux knows. Use names such as Enter, Esc, Tab, "
            "Up, Down, Space, Backspace, PageDown or Ctrl-d, or one character."
        )
    return name


class Shot(NamedTuple):
    """The screen at one moment."""

    text: str  # as tmux gives it, with colour codes
    cursor: tuple  # (column, row, shape), or () while the cursor is hidden


class Tmux:
    """A tmux server of its own, with ssm-tui in its only window."""

    PANE = "demo"
    STATE = "#{cursor_x},#{cursor_y},#{cursor_flag},#{cursor_shape},#{pane_dead},#{pane_dead_status}"

    def __init__(self, name: str, env: dict, folder: Path):
        self.command = ["tmux", "-L", name, "-f", os.devnull]
        self.env = env
        self.folder = folder
        self.socket_path = ""
        self.last_screen = ""
        # How the screen is read: -e with the colour codes, -p as text, and -N
        # with the spaces at the end of every line. Without -N tmux drops
        # those spaces, also when they have a background colour. Then a bar
        # that reaches the right edge of the screen ends after its last word.
        self.capture = ["capture-pane", "-e", "-p", "-N", "-t", self.PANE]

    def run(self, *words: str) -> str:
        done = subprocess.run(
            self.command + list(words),
            env=self.env,
            cwd=self.folder,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if done.returncode != 0:
            raise Fail(f"tmux {words[0]} failed: {done.stderr.strip() or 'no message'}")
        return done.stdout

    def start(self, program: list[str], cols: int, rows: int) -> None:
        # `remain-on-exit` keeps the last screen when the program stops, so
        # that a crash can be shown instead of "no server running".
        self.run(
            "start-server", ";",
            "set-option", "-g", "remain-on-exit", "on", ";",
            "set-option", "-g", "status", "off", ";",
            "set-option", "-g", "history-limit", "0", ";",
            "new-session", "-d", "-s", self.PANE, "-x", str(cols), "-y", str(rows),
            shlex.join(program),
        )  # fmt: skip
        self.socket_path = self.run("display-message", "-p", "#{socket_path}").strip()
        size = self.run("display-message", "-p", "-t", self.PANE, "#{pane_width}x#{pane_height}")
        if size.strip() != f"{cols}x{rows}":
            raise Fail(f"tmux made a screen of {size.strip()} instead of {cols}x{rows}.")
        try:
            self.run(*self.capture)
        except Fail:  # an old tmux, which does not know -N
            self.capture.remove("-N")
            self.run(*self.capture)
            print(
                "Note: this tmux is too old to keep the spaces at the end of a line (capture-pane -N).\n"
                "      A coloured bar that reaches the right edge of the screen will look too short in the GIF."
            )

    def press(self, key: str) -> None:
        self.run("send-keys", "-t", self.PANE, key)

    def type(self, text: str) -> None:
        # tmux takes a `;` at the end of a word as the end of the command.
        if text.endswith(";"):
            text = text[:-1] + "\\;"
        self.run("send-keys", "-t", self.PANE, "-l", "--", text)

    def shot(self) -> Shot:
        """Reads the screen, the cursor and whether the program still runs, at one moment."""
        # A line can still be shorter than the screen: tmux leaves out the
        # cells that the program never wrote to. `read_screen` fills them up.
        out = self.run(*self.capture, ";", "display-message", "-p", "-t", self.PANE, self.STATE)
        text, _, state = out.rstrip("\n").rpartition("\n")
        x, y, shown, shape, dead, status = (state.split(",") + [""] * 6)[:6]
        self.last_screen = text
        if dead == "1":
            raise Fail(f"ssm-tui stopped (exit status {status or 'unknown'}).")
        cursor = (int(x), int(y), shape or "default") if shown == "1" else ()
        return Shot(text, cursor)

    def stop(self) -> None:
        subprocess.run(
            self.command + ["kill-server"],
            env=self.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
        )
        # tmux leaves the file of its socket behind.
        if self.socket_path:
            try:
                os.unlink(self.socket_path)
            except OSError:
                pass


# ----------------------------------------------------- reading what tmux says


class Style(NamedTuple):
    """How a character looks. A colour is None (the usual one), a number
    from 0 to 255, or (red, green, blue)."""

    fg: object = None
    bg: object = None
    bold: bool = False
    dim: bool = False
    italic: bool = False
    underline: bool = False
    reverse: bool = False
    hidden: bool = False
    strike: bool = False


PLAIN = Style()
BLANK = (" ", PLAIN, 1)  # a cell is (text, style, width in columns)

_ESCAPE = re.compile(
    r"\x1b(?:"
    r"\[([0-9:;<=>?]*)[ -/]*([@-~])"  # ESC [ numbers letter: colours and more
    r"|\][^\x07\x1b]*(?:\x07|\x1b\\)?"  # ESC ] ... : a link or a title
    r"|[()*+].?"  # which character set
    r"|.?)",  # anything else of two characters
    re.S,
)
_SWITCHES = {
    1: ("bold", True),
    2: ("dim", True),
    3: ("italic", True),
    4: ("underline", True),
    7: ("reverse", True),
    8: ("hidden", True),
    9: ("strike", True),
    21: ("underline", True),
    23: ("italic", False),
    24: ("underline", False),
    27: ("reverse", False),
    28: ("hidden", False),
    29: ("strike", False),
    39: ("fg", None),
    49: ("bg", None),
}
# The old way to draw lines: letters that stand for line characters.
_LINE_LETTERS = dict(zip("`afgjklmnopqrstuvwxyz{|}~", "◆▒°±┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·"))


def _long_colour(parts: list[str], items: list[str], at: int):
    """Reads `5;n` (one of 256 colours) or `2;r;g;b` (any colour) after a 38
    or 48. Returns the colour and the place to read on from."""
    try:
        if len(parts) > 1:  # written with colons: 38:5:n or 38:2::r:g:b
            numbers = [int(part) for part in parts[1:] if part]
            if numbers[0] == 5:
                return numbers[1] & 255, at
            if numbers[0] == 2 and len(numbers) >= 4:
                return tuple(n & 255 for n in numbers[-3:]), at
            return None, at
        if items[at] == "5":
            return int(items[at + 1]) & 255, at + 2
        if items[at] == "2":
            return tuple(int(n) & 255 for n in items[at + 1 : at + 4]), at + 4
    except (ValueError, IndexError):
        pass
    return None, len(items)


def apply_colour_code(style: Style, code_text: str) -> Style:
    """The style after one colour code, such as `1;38;5;9` (bold, colour 9)."""
    items = code_text.split(";") if code_text else ["0"]
    at = 0
    while at < len(items):
        parts = items[at].split(":")
        at += 1
        try:
            code = int(parts[0] or 0)
        except ValueError:
            continue
        if code == 0:
            style = PLAIN
        elif code == 4 and parts[1:2] == ["0"]:
            style = style._replace(underline=False)
        elif code in _SWITCHES:
            name, value = _SWITCHES[code]
            style = style._replace(**{name: value})
        elif code == 22:
            style = style._replace(bold=False, dim=False)
        elif 30 <= code <= 37:
            style = style._replace(fg=code - 30)
        elif 40 <= code <= 47:
            style = style._replace(bg=code - 40)
        elif 90 <= code <= 97:
            style = style._replace(fg=code - 82)
        elif 100 <= code <= 107:
            style = style._replace(bg=code - 92)
        elif code in (38, 48, 58):  # 58 is the colour of the underline: read and dropped
            colour, at = _long_colour(parts, items, at)
            if colour is not None and code != 58:
                style = style._replace(**{"fg" if code == 38 else "bg": colour})
    return style


def cell_width(char: str) -> int:
    """How many columns a character takes: 0 for an accent that sits on the
    character before it, 2 for emoji and wide Asian characters, else 1."""
    if unicodedata.category(char) in ("Mn", "Me", "Cf"):
        return 0
    return 2 if unicodedata.east_asian_width(char) in "WF" else 1


def plain_text(capture: str) -> str:
    """A capture without its colour codes, to search for words in."""
    return _ESCAPE.sub("", capture).replace("\x0e", "").replace("\x0f", "")


def read_screen(capture: str, cols: int, rows: int) -> tuple:
    """Turns a capture into `rows` rows of `cols` cells."""
    grid, line, style, line_letters = [], [], PLAIN, False
    at = 0
    while at < len(capture):
        char = capture[at]
        if char == "\x1b":
            found = _ESCAPE.match(capture, at)
            if found.group(2) == "m":
                # tmux carries colours over to the next line, so `style` does too
                style = apply_colour_code(style, found.group(1))
            at = found.end()
            continue
        at += 1
        if char == "\n":
            grid.append(line)
            line = []
        elif char == "\x0e":
            line_letters = True
        elif char == "\x0f":
            line_letters = False
        elif char >= " " and char != "\x7f":
            if line_letters:
                char = _LINE_LETTERS.get(char, char)
            width = cell_width(char)
            if width:
                line.append((char, style, width))
                if width == 2:
                    line.append(("", style, 0))  # the right half of a wide character
            elif line:
                last = len(line) - (2 if line[-1][2] == 0 else 1)
                line[last] = (line[last][0] + char,) + line[last][1:]
    grid.append(line)
    grid = grid[:rows] + [[]] * (rows - len(grid))
    return tuple(tuple((line + [BLANK] * cols)[:cols]) for line in grid)


# -------------------------------------------------------------------- fonts

MAIN_FONT = {  # (bold, slanted) -> file
    (False, False): "DejaVuSansMono.ttf",
    (True, False): "DejaVuSansMono-Bold.ttf",
    (False, True): "DejaVuSansMono-Oblique.ttf",
    (True, True): "DejaVuSansMono-BoldOblique.ttf",
}
# Tried in this order for a character that the main font lacks.
OTHER_FONTS = (
    "DejaVuSans.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansMath-Regular.ttf",
    "FreeMono.ttf",
    "FreeSans.ttf",
    "FreeSerif.ttf",
    "NotoColorEmoji.ttf",
    "unifont.otf",
    "unifont_upper.otf",
)
FONT_FOLDERS = (
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "~/.local/share/fonts",
    "~/.fonts",
    "/Library/Fonts",
    "~/Library/Fonts",
    "/System/Library/Fonts",
)


def font_files() -> dict[str, str]:
    """Every font file on this computer: file name -> where it is."""
    found: dict[str, str] = {}
    for folder in FONT_FOLDERS:
        for top, _, names in os.walk(os.path.expanduser(folder)):
            for name in sorted(names):
                if name.lower().endswith((".ttf", ".otf", ".ttc")):
                    found.setdefault(name, os.path.join(top, name))
    return found


class FontFile:
    """Which characters a font file has.

    A font that lacks a character draws an empty box instead. To never get
    that box, the table of characters in the file (`cmap`) is read here,
    which needs no library besides Pillow.
    """

    def __init__(self, path: str):
        self.path = path
        self.colour = False
        self._glyph = lambda code: 0
        try:
            with open(path, "rb") as file:
                self._read(file.read())
        except (OSError, struct.error, LookupError, ValueError):
            pass  # a file that can't be read here counts as a font with no characters

    def has(self, char: str) -> bool:
        return self._glyph(ord(char)) != 0

    def _read(self, data: bytes) -> None:
        start = struct.unpack(">I", data[12:16])[0] if data[:4] == b"ttcf" else 0
        tables = {}
        for number in range(struct.unpack(">H", data[start + 4 : start + 6])[0]):
            entry = start + 12 + 16 * number
            tag, _, offset, _ = struct.unpack(">4sIII", data[entry : entry + 16])
            tables[tag] = offset
        # Emoji fonts keep coloured pictures in one of these tables.
        self.colour = any(tag in tables for tag in (b"CBDT", b"sbix", b"COLR", b"SVG "))
        cmap = tables[b"cmap"]
        best = None
        for number in range(struct.unpack(">H", data[cmap + 2 : cmap + 4])[0]):
            entry = cmap + 4 + 8 * number
            platform, encoding, offset = struct.unpack(">HHI", data[entry : entry + 8])
            form = struct.unpack(">H", data[cmap + offset : cmap + offset + 2])[0]
            # A table for all of Unicode is better than one for its first 65536 characters.
            worth = {(3, 10): 3, (0, 4): 3, (0, 6): 3, (3, 1): 2, (0, 3): 2}.get(
                (platform, encoding), 1 if platform == 0 else 0
            )
            if form in (4, 12) and worth and (best is None or worth > best[0]):
                best = (worth, form, cmap + offset)
        if best is None:
            return
        _, form, at = best
        if form == 12:  # groups of (first character, last character, first glyph)
            count = struct.unpack(">I", data[at + 12 : at + 16])[0]
            groups = [
                struct.unpack(">III", data[at + 16 + 12 * n : at + 28 + 12 * n])
                for n in range(count)
            ]
            ends = [group[1] for group in groups]

            def glyph(code: int) -> int:
                n = bisect.bisect_left(ends, code)
                if n < len(groups) and groups[n][0] <= code:
                    return groups[n][2] + code - groups[n][0]
                return 0

        else:  # form 4: segments, for characters up to U+FFFF
            double = struct.unpack(">H", data[at + 6 : at + 8])[0]
            count = double // 2

            def numbers(where: int) -> tuple:
                return struct.unpack(f">{count}H", data[where : where + double])

            ends = numbers(at + 14)
            starts = numbers(at + 16 + double)
            shifts = numbers(at + 16 + 2 * double)
            ranges_at = at + 16 + 3 * double
            ranges = numbers(ranges_at)

            def glyph(code: int) -> int:
                n = bisect.bisect_left(ends, code)
                if code > 0xFFFF or n >= count or starts[n] > code:
                    return 0
                if ranges[n] == 0:
                    return (code + shifts[n]) & 0xFFFF
                where = ranges_at + 2 * n + ranges[n] + 2 * (code - starts[n])
                found = struct.unpack(">H", data[where : where + 2])[0]
                return (found + shifts[n]) & 0xFFFF if found else 0

        self._glyph = glyph


# -------------------------------------- lines, blocks, arrows and dots as shapes
#
# These characters are drawn here and not taken from the font. A font leaves
# small gaps between two line characters and between two blocks; shapes that
# fill their cell to the edge join up exactly.

OVERSIZE = 8  # shapes are drawn this many times too large and then shrunk, which smooths curves

# The arms of the line characters U+2500 to U+257F, as up, right, down, left:
# 0 no arm, 1 a light line, 2 a heavy line, 3 a double line.
# `....` marks the dashed lines, round corners and slanted lines, drawn apart.
_ARMS = dict(
    zip(
        range(0x2500, 0x2580),
        """
        0101 0202 1010 2020 .... .... .... .... .... .... .... .... 0110 0210 0120 0220
        0011 0012 0021 0022 1100 1200 2100 2200 1001 1002 2001 2002 1110 1210 2110 1120
        2120 2210 1220 2220 1011 1012 2011 1021 2021 2012 1022 2022 0111 0112 0211 0212
        0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 1111 1112 1211 1212
        2111 1121 2121 2112 2211 1122 1221 2212 1222 2122 2221 2222 .... .... .... ....
        0303 3030 0310 0130 0330 0013 0031 0033 1300 3100 3300 1003 3001 3003 1310 3130
        3330 1013 3031 3033 0313 0131 0333 1303 3101 3303 1313 3131 3333 .... .... ....
        .... .... .... .... 0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010
        """.split(),
    )
)
# Dashed lines: (number of dashes, 1 light or 2 heavy, across or down).
_DASHES = {
    0x2504: (3, 1, "across"), 0x2505: (3, 2, "across"), 0x2506: (3, 1, "down"), 0x2507: (3, 2, "down"),
    0x2508: (4, 1, "across"), 0x2509: (4, 2, "across"), 0x250A: (4, 1, "down"), 0x250B: (4, 2, "down"),
    0x254C: (2, 1, "across"), 0x254D: (2, 2, "across"), 0x254E: (2, 1, "down"), 0x254F: (2, 2, "down"),
}  # fmt: skip
_SIDES = {"up": ("left", "right"), "down": ("left", "right"), "left": ("up", "down"), "right": ("up", "down")}
_ACROSS = {"up": "down", "down": "up", "left": "right", "right": "left"}


def line_shape(code: int, width: int, height: int, light: int, heavy: int) -> Image.Image:
    """A line character (U+2500 to U+257F) for a cell of `width` x `height` pixels."""
    big_w, big_h = width * OVERSIZE, height * OVERSIZE
    picture = Image.new("L", (big_w, big_h), 0)
    draw = ImageDraw.Draw(picture)
    thin, fat = light * OVERSIZE, heavy * OVERSIZE
    # The middle of the cell, where the lines of neighbouring cells meet.
    mid_x = ((width - light) // 2) * OVERSIZE + thin // 2
    mid_y = ((height - light) // 2) * OVERSIZE + thin // 2

    def box(x0: int, y0: int, x1: int, y1: int, ink: int = 255) -> None:
        if x1 > x0 and y1 > y0:
            draw.rectangle((x0, y0, x1 - 1, y1 - 1), fill=ink)

    def arm(direction: str, thick: int, beyond: int, ink: int = 255) -> None:
        """A bar from the edge of the cell to `beyond` past its middle."""
        half = thick // 2
        if direction == "up":
            box(mid_x - half, 0, mid_x + half, mid_y + beyond, ink)
        elif direction == "down":
            box(mid_x - half, mid_y - beyond, mid_x + half, big_h, ink)
        elif direction == "left":
            box(0, mid_y - half, mid_x + beyond, mid_y + half, ink)
        else:
            box(mid_x - beyond, mid_y - half, big_w, mid_y + half, ink)

    arms_text = _ARMS.get(code, "....")
    if arms_text != "....":
        arms = dict(zip(("up", "right", "down", "left"), map(int, arms_text)))
        thickness = {0: 0, 1: thin, 2: fat, 3: 3 * thin}
        # A double line is a bar three lines thick with its middle taken out again.
        for ink, thick in ((255, 3 * thin), (0, thin)):
            for direction, kind in arms.items():
                if kind == 3:
                    sides = [arms[side] for side in _SIDES[direction]]
                    beyond = thick // 2 if 3 in sides else thin // 2 if any(sides) else 0
                    arm(direction, thick, beyond, ink)
        for direction, kind in arms.items():
            if kind in (1, 2):
                sides = [arms[side] for side in _SIDES[direction]]
                doubles = sides.count(3)
                if doubles == 0:  # reach the far edge of the line it meets
                    beyond = max(thickness[side] for side in sides) // 2
                elif arms[_ACROSS[direction]]:  # goes straight through
                    beyond = 0
                elif doubles == 2:  # stops at the nearer of the two lines
                    beyond = -(thin // 2)
                else:  # a corner: goes on to the farther of the two lines
                    beyond = 3 * thin // 2
                arm(direction, thickness[kind], beyond)
    elif code in _DASHES:
        count, kind, direction = _DASHES[code]
        thick = thin if kind == 1 else fat
        length = big_w if direction == "across" else big_h
        gap = max(OVERSIZE, length // (count * 3))
        for number in range(count):
            first = number * length // count + gap // 2
            last = (number + 1) * length // count - (gap - gap // 2)
            if direction == "across":
                box(first, mid_y - thick // 2, last, mid_y + thick // 2)
            else:
                box(mid_x - thick // 2, first, mid_x + thick // 2, last)
    elif 0x256D <= code <= 0x2570:  # round corners: a quarter of a ring, and straight ends
        radius = min(mid_x, big_w - mid_x, mid_y, big_h - mid_y)
        to_right = code in (0x256D, 0x2570)
        to_bottom = code in (0x256D, 0x256E)
        centre_x = mid_x + radius if to_right else mid_x - radius
        centre_y = mid_y + radius if to_bottom else mid_y - radius
        outer, inner = radius + thin // 2, radius - thin // 2
        ring = Image.new("L", (big_w, big_h), 0)
        ring_draw = ImageDraw.Draw(ring)
        ring_draw.ellipse(
            (centre_x - outer, centre_y - outer, centre_x + outer - 1, centre_y + outer - 1), fill=255
        )
        if inner > 0:
            ring_draw.ellipse(
                (centre_x - inner, centre_y - inner, centre_x + inner - 1, centre_y + inner - 1), fill=0
            )
        quarter = (
            centre_x - outer if to_right else centre_x,
            centre_y - outer if to_bottom else centre_y,
            centre_x if to_right else centre_x + outer,
            centre_y if to_bottom else centre_y + outer,
        )
        picture.paste(ring.crop(quarter), quarter[:2])
        if to_bottom:
            box(mid_x - thin // 2, centre_y, mid_x + thin // 2, big_h)
        else:
            box(mid_x - thin // 2, 0, mid_x + thin // 2, centre_y)
        if to_right:
            box(centre_x, mid_y - thin // 2, big_w, mid_y + thin // 2)
        else:
            box(0, mid_y - thin // 2, centre_x, mid_y + thin // 2)
    else:  # slanted lines, from corner to corner
        if code in (0x2571, 0x2573):
            draw.line((big_w, 0, 0, big_h), fill=255, width=thin)
        if code in (0x2572, 0x2573):
            draw.line((0, 0, big_w, big_h), fill=255, width=thin)
    return picture.reduce(OVERSIZE)


# Quarter blocks: 1 top left, 2 top right, 4 bottom left, 8 bottom right.
_QUARTERS = {
    0x2596: 4, 0x2597: 8, 0x2598: 1, 0x2599: 13, 0x259A: 9,
    0x259B: 7, 0x259C: 11, 0x259D: 2, 0x259E: 6, 0x259F: 14,
}  # fmt: skip


def block_shape(code: int, width: int, height: int) -> Image.Image:
    """A block character (U+2580 to U+259F): a part of the cell, filled.

    A part is measured from the side that it touches. So the left half and
    the right half are equally wide, also in a cell with an odd number of
    pixels, and a frame made of such halves looks the same on both sides.
    """
    picture = Image.new("L", (width, height), 0)

    def pixels(size: int, eighths: int) -> int:
        """This many eighths of `size` pixels: a whole number, and at least one."""
        return max(1, int(size * eighths / 8 + 0.5))

    def fill(left: int, top: int, right: int, bottom: int) -> None:
        picture.paste(255, (left, top, right, bottom))

    def left(eighths: int) -> None:
        fill(0, 0, pixels(width, eighths), height)

    def right(eighths: int) -> None:
        fill(width - pixels(width, eighths), 0, width, height)

    def upper(eighths: int) -> None:
        fill(0, 0, width, pixels(height, eighths))

    def lower(eighths: int) -> None:
        fill(0, height - pixels(height, eighths), width, height)

    if code == 0x2580:  # upper half
        upper(4)
    elif code <= 0x2588:  # lower eighth, quarter, ... up to the full block
        lower(code - 0x2580)
    elif code <= 0x258F:  # left seven eighths, down to the left eighth
        left(0x2590 - code)
    elif code == 0x2590:  # right half
        right(4)
    elif code <= 0x2593:  # shades: a quarter, a half, three quarters of the ink
        picture.paste((64, 128, 191)[code - 0x2591], (0, 0, width, height))
    elif code == 0x2594:  # upper eighth
        upper(1)
    elif code == 0x2595:  # right eighth
        right(1)
    else:  # quarters of the cell
        half_w, half_h = pixels(width, 4), pixels(height, 4)
        corners = (
            (1, (0, 0, half_w, half_h)),
            (2, (width - half_w, 0, width, half_h)),
            (4, (0, height - half_h, half_w, height)),
            (8, (width - half_w, height - half_h, width, height)),
        )
        for bit, corner in corners:
            if _QUARTERS[code] & bit:
                fill(*corner)
    return picture


# Put after an arrow up or down that is the end of a scroll bar. See `Painter.frame`.
ON_A_BAR = "\x00"


def arrow_shape(code: int, width: int, height: int, light: int, baseline: int, on_a_bar: bool = False) -> Image.Image:
    """An arrow (U+2190 left, U+2191 up, U+2192 right, U+2193 down): a line
    with a filled head.

    DejaVu Sans Mono has these four, but at this size they come out as a few
    grey pixels. ssm-tui uses them in its texts and at the two ends of every
    scroll bar, so they are drawn here. The line is in the middle of the
    cell, where the lines of the line characters are.

    In a text the arrow is about as tall as a capital letter, and its line
    is a little thicker than a light line, so that it does not look faint
    beside the letters. `on_a_bar` is for the end of a scroll bar: the arrow
    fills the cell, and its line goes on to the edge of the cell where the
    bar is, so there is no gap between the two.

    All four are one shape, turned. It is filled one thin row at a time, as
    far to one side of the line as to the other. So a head is even on both
    sides, and the arrow down is exactly the arrow up, turned over.
    """
    upright = code in (0x2191, 0x2193)
    head_first = code in (0x2190, 0x2191)  # left and up: the head is where the arrow starts
    # Drawn as if it pointed up or down: `across` the arrow, and `along` it.
    across, along = (width, height) if upright else (height, width)
    thin = max(light * OVERSIZE, round(light * OVERSIZE * 1.75))  # how thick the line is
    middle = ((across - light) // 2) * OVERSIZE + light * OVERSIZE // 2  # the middle of the line
    if upright and on_a_bar:  # from near one edge of the cell to the other edge
        start, end = (2 * OVERSIZE, height * OVERSIZE) if head_first else (0, (height - 2) * OVERSIZE)
        half = (width - 1) * OVERSIZE // 2  # half the width of the head
    elif upright:  # it stands on the line that letters stand on
        end = baseline * OVERSIZE
        start = max(0, end - min(round(height * 0.68), width + 4) * OVERSIZE)
        half = (width - 1) * OVERSIZE // 2
    else:  # as wide as the cell, less half a pixel at each end
        start, end = OVERSIZE // 2, width * OVERSIZE - OVERSIZE // 2
        half = round(height * 0.22) * OVERSIZE
    half = max(half, thin)  # a head is at least twice as wide as the line
    head = min(round(half * 1.25), (end - start) * 2 // 3)  # how long the head is
    picture = Image.new("L", (across * OVERSIZE, along * OVERSIZE), 0)
    draw = ImageDraw.Draw(picture)
    for step in range(end - start):  # from the point of the head to the end of the line
        reach = max(1, round((step + 0.5) * half / head)) if step < head else thin / 2
        row = start + step if head_first else end - 1 - step
        draw.rectangle((round(middle - reach), row, round(middle + reach) - 1, row), fill=255)
    picture = picture.reduce(OVERSIZE)
    return picture if upright else picture.transpose(Image.Transpose.TRANSPOSE)


def braille_shape(code: int, width: int, height: int) -> Image.Image:
    """A Braille character (U+2800 to U+28FF): up to eight dots. ssm-tui
    uses them for its spinner."""
    picture = Image.new("L", (width * OVERSIZE, height * OVERSIZE), 0)
    draw = ImageDraw.Draw(picture)
    radius = width * OVERSIZE * 0.14
    columns = (width * OVERSIZE * 0.30, width * OVERSIZE * 0.70)
    lines = [height * OVERSIZE * (0.20 + 0.20 * number) for number in range(4)]
    places = ((0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3))
    for bit, (column, line) in enumerate(places):
        if (code - 0x2800) >> bit & 1:
            x, y = columns[column], lines[line]
            draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=255)
    return picture.reduce(OVERSIZE)


# ------------------------------------------------------- one character at a time


class Glyphs:
    """Draws one character as a small picture of the size of its cell.

    The picture is grey: 0 where there is no ink, 255 where there is. Lines,
    blocks, the four plain arrows and dots are drawn as shapes. Letters come
    from DejaVu Sans Mono. A character that it lacks comes from another
    installed font. When no font has it, a dot is drawn, never the empty box
    of a missing character.
    """

    def __init__(self, size: int):
        self.size = size
        self.files = font_files()
        self._infos: dict[str, FontFile] = {}
        self._fonts: dict[tuple, ImageFont.FreeTypeFont] = {}
        self._pictures: dict[tuple, Image.Image] = {}
        self._asked: dict[str, list[str]] = {}
        self.notes: dict[str, set[str]] = {}  # character the main font lacks -> how it was drawn
        self.shapes: set[str] = set()  # characters drawn as shapes

        self.faces = {}
        for face, name in MAIN_FONT.items():
            if name in self.files:
                self.faces[face] = self.files[name]
            elif not face[1]:
                raise Fail(
                    f"The font {name} is not installed. On Debian or Ubuntu: "
                    "sudo apt install fonts-dejavu-core"
                )
        regular = self.font(self.faces[(False, False)], size)
        self.cell_w = max(2, round(regular.getlength("M")))
        ascent, descent = regular.getmetrics()
        self.cell_h = ascent + descent
        self.baseline = ascent
        self.light = max(1, round(size / 14))  # thickness of a light line, in pixels
        self.heavy = 3 if self.light == 1 else 2 * self.light - self.light % 2
        self.underline_y = min(self.cell_h - self.light, ascent + max(1, round(size * 0.12)))
        self.strike_y = ascent - round(size * 0.28)

    def info(self, path: str) -> FontFile:
        if path not in self._infos:
            self._infos[path] = FontFile(path)
        return self._infos[path]

    def font(self, path: str, size: int) -> ImageFont.FreeTypeFont:
        if (path, size) not in self._fonts:
            self._fonts[(path, size)] = ImageFont.truetype(
                path, size, layout_engine=ImageFont.Layout.BASIC
            )
        return self._fonts[(path, size)]

    def get(self, text: str, bold: bool = False, slanted: bool = False, span: int = 1) -> Image.Image:
        """The picture of `text` for a cell `span` columns wide. It is grey
        (mode L), or in colour with see-through parts (mode RGBA) for emoji."""
        if len(text) > 1 and not text.endswith(ON_A_BAR):
            text = unicodedata.normalize("NFC", text)  # a letter and its accent: one character where Unicode has one
        key = (text, bold, slanted, span)
        if key not in self._pictures:
            self._pictures[key] = self._draw(text, bold, slanted, span)
        return self._pictures[key]

    def _draw(self, text: str, bold: bool, slanted: bool, span: int) -> Image.Image:
        width, height = self.cell_w * span, self.cell_h
        char, code = text[0], ord(text[0])
        if 0x2190 <= code <= 0x2193:
            self.shapes.add(char)
            return arrow_shape(code, width, height, self.light, self.baseline, text.endswith(ON_A_BAR))
        if 0x2500 <= code <= 0x259F or 0x2800 <= code <= 0x28FF:
            self.shapes.add(char)
            if code <= 0x257F:
                return line_shape(code, width, height, self.light, self.heavy)
            if code <= 0x259F:
                return block_shape(code, width, height)
            self.notes.setdefault(char, set()).add("drawn here as dots")
            return braille_shape(code, width, height)

        # The main font: in the wanted weight and slant first, then plainer.
        for face in dict.fromkeys(((bold, slanted), (bold, False), (False, slanted), (False, False))):
            path = self.faces.get(face)
            if path and self.info(path).has(char):
                picture = self._from_main_font(path, text, width, height)
                if picture.getbbox() or not char.strip():
                    return picture

        # A character with no agreed picture (not in Unicode, or for private
        # use) gets a dot: what a font draws for it is anybody's guess.
        agreed = unicodedata.category(char) not in ("Cn", "Co", "Cs")
        # An emoji is two columns wide: for those, a font with colour comes first.
        emoji = span == 2 and unicodedata.category(char) == "So"
        for path in self._other_fonts(char, bold, emoji) if agreed else ():
            info = self.info(path)
            if info.has(char):
                draw = self._in_colour if info.colour else self._fitted
                picture = draw(path, self._known(info, text), width, height)
                if picture is not None:
                    how = "taken from " + os.path.basename(path) + (", in colour" if info.colour else "")
                    self.notes.setdefault(char, set()).add(how)
                    return picture

        why = "no installed font has it" if agreed else "it has no agreed picture"
        self.notes.setdefault(char, set()).add(f"{why}: drawn as a dot")
        picture = Image.new("L", (width * OVERSIZE, height * OVERSIZE), 0)
        middle_x, middle_y, radius = width * OVERSIZE / 2, height * OVERSIZE / 2, self.cell_w * OVERSIZE * 0.22
        ImageDraw.Draw(picture).ellipse(
            (middle_x - radius, middle_y - radius, middle_x + radius, middle_y + radius), fill=255
        )
        return picture.reduce(OVERSIZE)

    @staticmethod
    def _known(info: FontFile, text: str) -> str:
        """`text` without the accents that this font lacks."""
        return text[0] + "".join(char for char in text[1:] if info.has(char))

    def _from_main_font(self, path: str, text: str, width: int, height: int) -> Image.Image:
        font = self.font(path, self.size)
        picture = Image.new("L", (width, height), 0)
        x = round((width - font.getlength(text[0])) / 2)
        ImageDraw.Draw(picture).text(
            (x, self.baseline), self._known(self.info(path), text), font=font, fill=255, anchor="ls"
        )
        return picture

    def _other_fonts(self, char: str, bold: bool, colour_first: bool):
        """Other font files that may have `char`: the known good ones first,
        then whatever `fc-list` finds on this computer."""
        names = ("DejaVuSans-Bold.ttf",) + OTHER_FONTS if bold else OTHER_FONTS
        known = [self.files[name] for name in names if name in self.files]
        if colour_first:
            known.sort(key=lambda path: not self.info(path).colour)  # keeps the order otherwise
        yield from known
        if char not in self._asked:
            self._asked[char] = []
            if shutil.which("fc-list"):
                listing = subprocess.run(
                    ["fc-list", f":charset={ord(char):x}", "file"],
                    capture_output=True,
                    text=True,
                    errors="replace",
                )
                self._asked[char] = sorted(
                    line.rstrip().rstrip(":") for line in listing.stdout.splitlines() if line.strip()
                )
        yield from self._asked[char]

    def _fitted(self, path: str, text: str, width: int, height: int) -> Image.Image | None:
        """A character from a font with other proportions: made smaller
        until it fits the cell, and put in its middle."""
        try:
            font = self.font(path, self.size)
            left, top, right, bottom = font.getbbox(text, anchor="ls")
            if right <= left or bottom <= top:
                return None
            middle = (top + bottom) / 2  # where its middle is at full size
            for smaller in range(self.size - 1, 3, -1):
                if right - left <= width and bottom - top <= height:
                    break
                font = self.font(path, smaller)
                left, top, right, bottom = font.getbbox(text, anchor="ls")
        except OSError:
            return None
        x = round((width - (right - left)) / 2) - left
        y = self.baseline + round(middle - (top + bottom) / 2)
        y = max(-top, min(y, height - bottom))
        picture = Image.new("L", (width, height), 0)
        ImageDraw.Draw(picture).text((x, y), text, font=font, fill=255, anchor="ls")
        return picture if picture.getbbox() else None

    def _in_colour(self, path: str, text: str, width: int, height: int) -> Image.Image | None:
        """An emoji. Most emoji fonts have pictures of one size only, so the
        picture is drawn at that size and then shrunk to the cell."""
        for size in (self.size, 109, 128, 136, 96, 72, 64, 48, 32, 20):
            try:
                font = self.font(path, size)
                _, _, right, bottom = font.getbbox(text)
                break
            except OSError:
                continue
        else:
            return None
        big = Image.new("RGBA", (max(1, right) + 4, max(1, bottom) + 4), (0, 0, 0, 0))
        try:
            ImageDraw.Draw(big).text((0, 0), text, font=font, embedded_color=True)
        except OSError:
            return None
        inked = big.getbbox()
        if not inked:
            return None
        big = big.crop(inked)
        fit = min(1.0, (width - 1) / big.width, (height - 2) / big.height)
        small = big.resize(
            (max(1, round(big.width * fit)), max(1, round(big.height * fit))), Image.Resampling.LANCZOS
        )
        picture = Image.new("RGBA", (width, height), (0, 0, 0, 0))
        picture.paste(small, ((width - small.width) // 2, (height - small.height) // 2))
        return picture


# ---------------------------------------------------------- the whole screen


class TooManyColours(Exception):
    pass


def _is_bar(cell: tuple) -> bool:
    """Is this cell a piece of a scroll bar: a line or a block that goes up and down?"""
    return cell[0] in ("│", "┃", "║", "█", "▐", "▌", "┆", "┇", "┊", "┋", "╎", "╏")


def scroll_bar_ends(screen: tuple) -> tuple:
    """Marks the arrows that are the two ends of a scroll bar: an arrow up
    with a bar under it, and an arrow down with a bar over it. They are drawn
    so that they touch the bar. An arrow in a text stays as it is."""
    rows = [list(row) for row in screen]
    for line, row in enumerate(screen):
        for column, cell in enumerate(row):
            if cell[0] not in ("↑", "↓"):
                continue
            other = line + (1 if cell[0] == "↑" else -1)
            if 0 <= other < len(screen) and column < len(screen[other]) and _is_bar(screen[other][column]):
                rows[line][column] = (cell[0] + ON_A_BAR,) + cell[1:]
    return tuple(tuple(row) for row in rows)


# The line under the screen: the key in a small box, then what it does.
CAPTION_KEY = Style(fg=hex_colour("#0d1117"), bg=hex_colour("#9da7b3"), bold=True)
CAPTION_TEXT = Style(fg=hex_colour("#b1bac4"))


def caption_row(key: str, text: str, cols: int) -> tuple:
    """The caption as one row of cells, like a row of the screen."""
    cells = [BLANK]
    for part, style in ((f" {key} " if key else "", CAPTION_KEY), ("  " if key and text else "", PLAIN), (text, CAPTION_TEXT)):
        for char in part:
            width = cell_width(char)
            if width:
                cells.append((char, style, width))
                if width == 2:
                    cells.append(("", style, 0))
    return tuple((cells + [BLANK] * cols)[:cols])


class Painter:
    """Draws a screen of cells as a picture.

    A picture here is not made of colours but of colour numbers (mode L),
    and every picture uses the same list of colours. That list becomes the
    one palette of the GIF. So a colour is exactly the same in every frame,
    and a flat background stays flat: nothing flickers and nothing is dotted.
    """

    def __init__(self, cols: int, rows: int, font_size: int, captions: bool = False):
        self.glyphs = Glyphs(font_size)
        self.cols, self.rows = cols, rows
        # With captions the picture is two lines taller than the screen: a
        # thin line under the screen, and under it the key and what it does.
        self.more_rows = 2 if captions else 0
        glyphs = self.glyphs
        self.left = glyphs.cell_w + 1  # room around the screen, and the thin line
        self.top = glyphs.cell_h // 2 + 1
        self.size = (
            cols * glyphs.cell_w + 2 * self.left,
            (rows + self.more_rows) * glyphs.cell_h + 2 * self.top,
        )
        self.begin(8)

    def begin(self, shades: int, nearest: bool = False) -> None:
        """Forgets all colours and starts again.

        `shades` is how many steps there are from paper to ink at the edge
        of a letter. More steps look smoother and need more colours.
        `nearest` means: when the list of colours is full, take the nearest
        colour that is already in it.
        """
        self.shades, self.nearest = shades, nearest
        self.colours: list[tuple] = []
        self._numbers: dict[tuple, int] = {}
        self._tables: dict[tuple, list[int]] = {}
        self._tiles: dict[tuple, Image.Image] = {}
        self._strips: dict[tuple, Image.Image] = {}
        self.paper = hex_colour(BACKGROUND)
        self.ink = hex_colour(FOREGROUND)
        self.black = hex_colour(ANSI_COLOURS[0])
        self.black_on_paper = hex_colour(BLACK_ON_BACKGROUND)
        self.empty = Image.new("L", self.size, self.number(self.paper))
        draw = ImageDraw.Draw(self.empty)
        edge = self.number(hex_colour(EDGE))
        draw.rectangle((0, 0, self.size[0] - 1, self.size[1] - 1), outline=edge)
        if self.more_rows:  # the line between the screen and the caption
            y = self.top + self.rows * self.glyphs.cell_h + self.glyphs.cell_h // 2
            draw.line((0, y, self.size[0] - 1, y), fill=edge)

    def number(self, colour: tuple) -> int:
        """The number of a colour in the list, added to the list when new."""
        number = self._numbers.get(colour)
        if number is None:
            if len(self.colours) < MOST_COLOURS:
                number = len(self.colours)
                self.colours.append(colour)
            elif self.nearest:
                number = min(
                    range(len(self.colours)),
                    key=lambda n: sum((a - b) ** 2 for a, b in zip(self.colours[n], colour)),
                )
            else:
                raise TooManyColours
            self._numbers[colour] = number
        return number

    def colours_of(self, style: Style) -> tuple[tuple, tuple]:
        """Ink and paper of a cell, as (red, green, blue)."""

        def resolve(colour, usual):
            if colour is None:
                return usual
            return numbered_colour(colour) if isinstance(colour, int) else tuple(colour)

        ink, paper = resolve(style.fg, self.ink), resolve(style.bg, self.paper)
        if style.reverse:
            ink, paper = paper, ink
        if ink == self.black and paper == self.paper:
            ink = self.black_on_paper  # black on the background could not be seen
        if style.dim:
            ink = mix(paper, ink, DIM, 1.0)
        if style.hidden:
            ink = paper
        return ink, paper

    def table(self, ink: tuple, paper: tuple) -> list[int]:
        """For every amount of ink in a pixel (0 to 255), the colour number."""
        table = self._tables.get((ink, paper))
        if table is None:
            last = self.shades - 1
            numbers = [self.number(mix(paper, ink, step / last)) for step in range(self.shades)]
            table = [numbers[(amount * last + 127) // 255] for amount in range(256)]
            self._tables[(ink, paper)] = table
        return table

    def tile(self, text: str, ink: tuple, paper: tuple, style: Style, span: int) -> Image.Image:
        """One cell with its character, in colour numbers."""
        key = (text, ink, paper, style.bold, style.italic, style.underline, style.strike, span)
        tile = self._tiles.get(key)
        if tile is None:
            glyphs = self.glyphs
            picture = glyphs.get(text, style.bold, style.italic, span)
            if picture.mode == "RGBA":
                tile = self._emoji_tile(picture, paper)
            else:
                if style.underline or style.strike:
                    # The line through crossed-out text is fainter than the
                    # letters, so that the letters can still be read.
                    lines = Image.new("L", picture.size, 0)
                    draw = ImageDraw.Draw(lines)
                    for wanted, y, ink_part in (
                        (style.underline, glyphs.underline_y, 255),
                        (style.strike, glyphs.strike_y, STRIKE),
                    ):
                        if wanted:
                            draw.rectangle((0, y, picture.width - 1, y + glyphs.light - 1), fill=ink_part)
                    picture = ImageChops.lighter(picture, lines)
                tile = picture.point(self.table(ink, paper))
            self._tiles[key] = tile
        return tile

    def _emoji_tile(self, picture: Image.Image, paper: tuple) -> Image.Image:
        on_paper = Image.new("RGB", picture.size, paper)
        on_paper.paste(picture, (0, 0), picture)
        few = on_paper.quantize(EMOJI_COLOURS, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
        rgb = few.getpalette()
        table = [0] * 256
        for _, number in few.getcolors():
            table[number] = self.number(tuple(rgb[number * 3 : number * 3 + 3]))
        tile = Image.frombytes("L", few.size, few.tobytes()).point(table)
        # Around the emoji the paper keeps exactly its own colour.
        outside = picture.getchannel("A").point([255] + [0] * 255)
        tile.paste(self.number(paper), (0, 0), outside)
        return tile

    def strip(self, row: tuple, cursor: tuple | None) -> Image.Image:
        """One row of the screen. `cursor` is (column, shape) when the cursor is in it."""
        strip = self._strips.get((row, cursor))
        if strip is None:
            glyphs = self.glyphs
            width, height = glyphs.cell_w, glyphs.cell_h
            strip = Image.new("L", (self.cols * width, height), self.number(self.paper))
            for column, (text, style, span) in enumerate(row):
                if span == 0:
                    continue
                ink, paper = self.colours_of(style)
                here = cursor is not None and column <= cursor[0] < column + span
                block = here and cursor[1] not in ("bar", "underline")
                if block:  # a block cursor: the cell in the colours of the cursor
                    ink, paper = self.paper, hex_colour(CURSOR)
                x = column * width
                if text.strip() or style.underline or style.strike:
                    strip.paste(self.tile(text, ink, paper, style, span), (x, 0))
                elif paper != self.paper:
                    strip.paste(self.number(paper), (x, 0, x + span * width, height))
                if here and not block:
                    thick = max(2, glyphs.light * 2)
                    area = (x, 0, x + thick, height) if cursor[1] == "bar" else (x, height - thick, x + width, height)
                    strip.paste(self.number(hex_colour(CURSOR)), area)
            self._strips[(row, cursor)] = strip
        return strip

    def frame(self, screen: tuple, cursor: tuple, caption: tuple | None = None) -> Image.Image:
        """The whole screen. `cursor` is (column, row, shape), or () when
        hidden. `caption` is (key, text) for the line under the screen."""
        frame = self.empty.copy()
        height = self.glyphs.cell_h
        for line, row in enumerate(screen):
            here = (cursor[0], cursor[2]) if cursor and cursor[1] == line else None
            frame.paste(self.strip(row, here), (self.left, self.top + line * height))
        if self.more_rows and caption:
            row = caption_row(caption[0], caption[1], self.cols)
            frame.paste(self.strip(row, None), (self.left, self.top + (self.rows + 1) * height))
        return frame

    def frames(self, shots: list[Shot], captions: list | None = None) -> list[Image.Image]:
        """All screens as pictures that share one list of colours."""
        captions = captions or [None] * len(shots)
        screens = [
            (scroll_bar_ends(read_screen(shot.text, self.cols, self.rows)), shot.cursor, caption)
            for shot, caption in zip(shots, captions)
        ]
        for shades in (16, 12, 8, 6, 5, 4, 3, 2):
            self.begin(shades)
            try:
                return [self.frame(*screen) for screen in screens]
            except TooManyColours:
                continue
        # More than 255 colours even with hard edges: similar colours share a place.
        self.begin(2, nearest=True)
        return [self.frame(*screen) for screen in screens]

    def as_picture(self, frame: Image.Image) -> Image.Image:
        """A frame with its colours, ready to save or to compare."""
        picture = Image.frombytes("P", frame.size, frame.tobytes())
        picture.putpalette([value for colour in self.colours for value in colour])
        return picture


# ------------------------------------------------------------------ the GIF

_ANY = [0] + [255] * 255  # turns "how much changed" into "changed at all"


def lzw(data: bytes, bits: int) -> bytes:
    """Packs the colour numbers of a picture the way a GIF wants them: as
    LZW codes, in blocks of at most 255 bytes."""
    clear, stop = 1 << bits, (1 << bits) + 1
    out = bytearray()
    waiting, held = clear, bits + 1  # bits not written yet, and how many
    width, free = bits + 1, stop + 1  # bits per code, and the next unused code
    known: dict[int, int] = {}  # (code so far, next byte) -> code
    stream = iter(data)
    so_far = next(stream)
    for byte in stream:
        key = so_far << 8 | byte
        code = known.get(key)
        if code is not None:
            so_far = code
            continue
        waiting |= so_far << held
        held += width
        if free < 4096:
            if free == 1 << width:
                width += 1
            known[key] = free
            free += 1
        else:  # all codes are used up: start again
            waiting |= clear << held
            held += width
            known = {}
            width, free = bits + 1, stop + 1
        while held >= 8:
            out.append(waiting & 255)
            waiting >>= 8
            held -= 8
        so_far = byte
    waiting |= so_far << held
    held += width
    if free < 4096 and free == 1 << width:
        width += 1
    waiting |= stop << held
    held += width
    while held > 0:
        out.append(waiting & 255)
        waiting >>= 8
        held -= 8
    packed = bytearray([bits])
    for start in range(0, len(out), 255):
        block = out[start : start + 255]
        packed.append(len(block))
        packed += block
    packed.append(0)
    return bytes(packed)


def whole_cells(changed: Image.Image, grid: tuple) -> Image.Image:
    """Widens every changed pixel to the whole character cell around it."""
    left, top, cell_w, cell_h, cols, rows = grid
    area = (left, top, left + cols * cell_w, top + rows * cell_h)
    per_cell = changed.crop(area).reduce((1, cell_h)).point(_ANY).reduce((cell_w, 1)).point(_ANY)
    wide = changed.copy()
    wide.paste(per_cell.resize((cols * cell_w, rows * cell_h), Image.Resampling.NEAREST), area[:2])
    return ImageChops.lighter(wide, changed)


def hundredths_of(seconds: list[float]) -> list[int]:
    """Frame times as a GIF stores them: whole hundredths of a second. What
    rounding takes from one frame goes to the next, so the total stays right."""
    result, owed = [], 0.0
    for time_shown in seconds:
        hundredths = max(2, round((time_shown + owed) * 100))  # browsers slow down anything shorter
        owed += time_shown - hundredths / 100
        result.append(hundredths)
    return result


def write_gif(path: Path, frames: list, hundredths: list[int], colours: list[tuple], grid: tuple) -> None:
    """Writes the frames as one GIF that repeats for ever.

    There is one palette for all frames. After the first frame, only the
    part of the screen that changed is stored: the smallest box around the
    changes, and inside it the cells that stayed the same are see-through.
    """
    width, height = frames[0].size
    see_through = len(colours)  # one number past the real colours
    bits = max(2, see_through.bit_length())
    palette = bytes(value for colour in colours for value in colour).ljust(3 << bits, b"\0")
    out = bytearray(b"GIF89a")
    out += struct.pack("<HHBBB", width, height, 0xF0 | (bits - 1), 0, 0)
    out += palette
    out += b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00"  # repeat for ever
    nothing = Image.new("L", (width, height), see_through)
    shown = None
    for frame, time_shown in zip(frames, hundredths):
        if shown is None:
            box, flags, packed = (0, 0, width, height), 0x04, lzw(frame.tobytes(), bits)
        else:
            changed = ImageChops.difference(shown, frame).point(_ANY)
            box = changed.getbbox()
            flags, packed = 0x04, lzw(frame.crop(box).tobytes(), bits)
            patch = Image.composite(frame, nothing, whole_cells(changed, grid)).crop(box)
            with_gaps = lzw(patch.tobytes(), bits)
            if len(with_gaps) < len(packed):
                flags, packed = 0x05, with_gaps
        # 0x04: leave this frame on screen for the next one. 0x01: one colour is see-through.
        out += struct.pack("<BBBBHBB", 0x21, 0xF9, 4, flags, time_shown, see_through if flags & 1 else 0, 0)
        out += struct.pack("<BHHHHB", 0x2C, box[0], box[1], box[2] - box[0], box[3] - box[1], 0)
        out += packed
        shown = frame
    out += b"\x3b"
    path.write_bytes(out)


def check_gif(path: Path, pictures: list, hundredths: list[int]) -> None:
    """Reads the GIF back with Pillow and compares every frame with what was drawn."""
    with Image.open(path) as gif:
        if getattr(gif, "n_frames", 1) != len(pictures):
            raise Fail(f"The GIF has {getattr(gif, 'n_frames', 1)} frames instead of {len(pictures)}.")
        if gif.info.get("loop") != 0:
            raise Fail("The GIF does not repeat for ever.")
        for number, picture in enumerate(pictures):
            gif.seek(number)
            if gif.info.get("duration") != hundredths[number] * 10:
                raise Fail(f"Frame {number + 1} of the GIF has the wrong time.")
            if ImageChops.difference(gif.convert("RGB"), picture.convert("RGB")).getbbox():
                raise Fail(f"Frame {number + 1} of the GIF differs from what was drawn.")


# ------------------------------------------------------------- the scenario

# What a step does, and the other words it may have.
STEP_WORDS = {
    "wait_for": {"hold", "expect", "show", "say"},
    "key": {"times", "hold", "watch", "every", "after", "expect", "show", "say", "label"},
    "type": {"each", "hold", "expect", "show", "say"},
    "pause": set(),
    "watch": {"every", "after", "expect", "say"},
}
# How a key is written in the caption, when its name is not clear enough.
KEY_SHOWN = {"Down": "↓", "Up": "↑", "Left": "←", "Right": "→"}
HOLD = 0.5  # seconds a screen stays, when a step does not say
EACH = 0.1  # seconds per typed letter, when a step does not say
EVERY = 0.25  # seconds between two frames of a `watch`, when a step does not say


class Scenario(NamedTuple):
    steps: list  # what to do, in order
    program_args: list  # options for ssm-tui
    stand_in_args: list  # options for the stand-in
    busy: list  # texts that mean "not finished yet"
    screen: tuple  # (columns, lines) that the steps were written for
    show_keys: bool  # write the key of every step under the screen


def kind_of(step) -> str:
    """Which of the five kinds a step is. A key step may have `watch` too."""
    if not isinstance(step, dict):
        raise Fail("it must look like {\"key\": \"Down\"}.")
    kinds = [word for word in ("wait_for", "key", "type", "pause") if word in step]
    if not kinds and "watch" in step:
        kinds = ["watch"]
    if len(kinds) != 1:
        raise Fail(f"it must have exactly one of: {', '.join(STEP_WORDS)}.")
    return kinds[0]


def check_step(step) -> None:
    """Stops with a message when a step has a word or a value that makes no sense."""
    kind = kind_of(step)
    unknown = set(step) - STEP_WORDS[kind] - {kind}
    if unknown:
        raise Fail(f"a `{kind}` step does not know {sorted(unknown)}. It knows: {sorted(STEP_WORDS[kind])}.")

    def number(word: str, least: float) -> bool:
        value = step[word]
        return isinstance(value, (int, float)) and not isinstance(value, bool) and least <= value <= 600

    for word in ("hold", "each", "pause", "watch", "every"):
        least = 0.05 if word == "every" else 0
        if word in step and not number(word, least):
            raise Fail(f"`{word}` must be a number of seconds, from {least} to 600.")
    if "times" in step and not (number("times", 1) and isinstance(step["times"], int)):
        raise Fail("`times` must be a whole number, from 1 to 600.")
    if "hold" in step and "watch" in step:
        raise Fail("use `hold` or `watch`, not both.")
    for word in ("every", "after"):
        if word in step and "watch" not in step:
            raise Fail(f"`{word}` needs `watch`.")
    if "show" in step and not isinstance(step["show"], bool):
        raise Fail("`show` must be True or False.")
    if step.get("show") is False:
        no_use = [f"`{word}`" for word in ("hold", "each", "watch", "say", "label") if word in step]
        if no_use:
            raise Fail(f"with \"show\": False the step gets no frame, so {' and '.join(no_use)} would do nothing.")
    for word in ("wait_for", "expect", "after"):
        texts = listed(step.get(word, "text"))
        if not texts or not all(isinstance(text, str) and text for text in texts):
            raise Fail(f"`{word}` must be a text, or a list of texts.")
    for word in ("say", "label"):
        if word in step and not (isinstance(step[word], str) and step[word].strip()):
            raise Fail(f"`{word}` must be a text.")
    if kind == "type" and not (isinstance(step["type"], str) and step["type"]):
        raise Fail("`type` must be the text to type.")
    if kind == "key":
        key = step["key"]
        if not isinstance(key, str) or not key:
            raise Fail("`key` must be one character or the name of a key.")
        if len(key) > 1:
            tmux_key(key)  # stops when tmux does not know the name


def load_scenario(path: Path) -> Scenario:
    """Reads the scenario file and checks it, before anything is started."""
    if not path.is_file():
        raise Fail(f"The scenario {path} does not exist.")
    try:
        found = runpy.run_path(str(path))
    except Exception as problem:  # a mistake in the scenario file
        raise Fail(f"Could not read {path}: {type(problem).__name__}: {problem}") from None
    steps = found.get("STEPS")
    if not isinstance(steps, list) or not steps:
        raise Fail(f"{path} must have a list named STEPS with at least one step.")
    for number, step in enumerate(steps, 1):
        try:
            check_step(step)
        except Fail as problem:
            raise Fail(f"Step {number} of {path}, {step!r}: {problem}") from None
    if kind_of(steps[0]) != "wait_for":
        raise Fail(f"The first step of {path} must be a `wait_for`: it says when ssm-tui has started.")

    def words(name: str) -> list[str]:
        value = found.get(name, [])
        if not isinstance(value, (list, tuple)) or not all(isinstance(word, (str, int, float)) for word in value):
            raise Fail(f"{name} in {path} must be a list, such as [\"--region\", \"us-east-1\"].")
        return [str(word) for word in value]

    program_args, stand_in_args, busy = words("PROGRAM_ARGS"), words("STAND_IN_ARGS"), words("BUSY")
    if any(word.startswith(("-p", "--profile")) for word in program_args):
        raise Fail("PROGRAM_ARGS must not name a profile: the demo uses made-up keys only.")
    if any(word.startswith("--port") for word in stand_in_args):
        raise Fail("STAND_IN_ARGS must not name a port: use the option --port of record_demo.py.")
    screen = found.get("SCREEN", (110, 30))
    if (
        not isinstance(screen, (list, tuple))
        or len(screen) != 2
        or not all(isinstance(number, int) and not isinstance(number, bool) for number in screen)
    ):
        raise Fail(f"SCREEN in {path} must be (columns, lines), such as (110, 30).")
    show_keys = found.get("SHOW_KEYS", False)
    if not isinstance(show_keys, bool):
        raise Fail(f"SHOW_KEYS in {path} must be True or False.")
    return Scenario(steps, program_args, stand_in_args, busy, tuple(screen), show_keys)


def listed(value) -> list:
    """A text, or a list of texts, as a list."""
    if value is None:
        return []
    return list(value) if isinstance(value, (list, tuple)) else [value]


class Player:
    """Plays the steps and collects the screens with the time each one stays."""

    QUIET = 0.4  # seconds without a change before a screen counts as finished
    REACT = 1.5  # seconds a key may take to show its first effect
    PATIENCE = 20.0  # the longest wait for a screen to finish

    def __init__(self, tmux: Tmux, busy: list[str], show_keys: bool = False):
        self.tmux = tmux
        self.busy = busy
        self.show_keys = show_keys
        self.shots: list[Shot] = []
        self.seconds: list[float] = []
        self.captions: list[tuple | None] = []  # (key, text) under each screen, or None
        self.caption: tuple | None = None  # the caption of the step that is played now
        # The screen after the last step, also when that step is not in the GIF.
        self.seen: Shot | None = None

    def keep(self, shot: Shot, seconds: float) -> None:
        """Adds a screen. The same screen twice in a row is one frame that stays longer."""
        if self.shots and self.shots[-1] == shot and self.captions[-1] == self.caption:
            self.seconds[-1] += seconds
        else:
            self.shots.append(shot)
            self.seconds.append(seconds)
            self.captions.append(self.caption)

    def caption_of(self, step: dict, key: str = "") -> tuple | None:
        """What stands under the screen for this step: (key, text), or None for nothing."""
        key = KEY_SHOWN.get(key, key) if self.show_keys else ""
        text = step.get("say", "")
        return (key, text) if key or text else None

    def first_change(self, before: Shot | None) -> Shot:
        """The screen now. After a key press (`before` is the screen from
        before it) the first change may take a moment, so it is waited for."""
        start = time.monotonic()
        shot = self.tmux.shot()
        while before is not None and shot == before and time.monotonic() - start < self.REACT:
            time.sleep(0.03)
            shot = self.tmux.shot()
        return shot

    def settled(self, before: Shot | None = None, needed: list[str] = ()) -> Shot:
        """Waits until the screen has stopped changing, and returns it.

        The screen is read again and again. It counts as finished when it
        stayed the same for QUIET seconds. A spinner keeps the screen
        changing, so no frame is taken in the middle of loading: that is why
        the frames are the same every run. A screen with a busy text, or
        without a `needed` text, does not count as finished either.
        """
        start = time.monotonic()
        shot = self.first_change(before)
        same_since = time.monotonic()
        while True:
            time.sleep(0.05)
            again = self.tmux.shot()
            now = time.monotonic()
            if again != shot:
                shot, same_since = again, now
            elif now - same_since >= self.QUIET:
                text = plain_text(shot.text)
                if not any(busy in text for busy in self.busy) and all(word in text for word in needed):
                    return shot
            if now - start > self.PATIENCE:
                text = plain_text(shot.text)
                missing = [word for word in needed if word not in text]
                waiting = [busy for busy in self.busy if busy in text]
                if missing:
                    reason = f"did not show {' and '.join(repr(word) for word in missing)}"
                elif now - same_since >= self.QUIET:
                    reason = f"still showed {waiting[0]!r}"
                else:
                    reason = "kept changing"
                raise Fail(f"The screen {reason} after {self.PATIENCE:.0f} seconds.")

    def watch(
        self, seconds: float, every: float, expect: list[str], before: Shot | None = None, after: list[str] = ()
    ) -> None:
        """Takes a frame every `every` seconds, for things that move on their
        own: a spinner, or a message that counts down. Each text in `expect`
        must be on at least one of these frames. With `after`, the first
        frame is taken when those texts are on the screen."""
        shot = self.first_change(before)
        start = time.monotonic()
        while not all(word in plain_text(shot.text) for word in after):
            if time.monotonic() - start > self.PATIENCE:
                missing = [word for word in after if word not in plain_text(shot.text)]
                shown = " and ".join(repr(word) for word in missing)
                raise Fail(f"The screen did not show {shown} after {self.PATIENCE:.0f} seconds.")
            time.sleep(0.03)
            shot = self.tmux.shot()
        start = time.monotonic()
        missing = list(expect)
        taken = 0
        while True:
            self.keep(shot, every)
            text = plain_text(shot.text)
            missing = [word for word in missing if word not in text]
            taken += 1
            if taken * every >= seconds:
                break
            time.sleep(max(0.0, start + taken * every - time.monotonic()))
            shot = self.tmux.shot()
        self.seen = shot
        if missing:
            shown = " and ".join(repr(word) for word in missing)
            raise Fail(f"{shown} did not come on the screen in these {seconds} seconds.")

    def play(self, steps: list[dict]) -> None:
        for number, step in enumerate(steps, 1):
            first = len(self.shots)
            try:
                self.do(step, kind_of(step))
            except Fail as problem:
                raise Fail(f"Step {number}, {step!r}: {problem}") from None
            made = len(self.shots) - first
            if step.get("show") is False:
                note = "not shown"
            elif made:
                note = f"{made} new frame{'s' * (made != 1)}"
            else:
                note = "the screen did not change"
            print(f"  step {number:2}  {note:26}  {step!r}", flush=True)
        if not self.shots:
            raise Fail("No step shows its screen, so there is nothing to make a GIF of.")

    def do(self, step: dict, kind: str) -> None:
        expect = listed(step.get("expect"))
        shown = step.get("show", True)  # False: do the step, but take no frame of it
        if kind != "pause":
            self.caption = self.caption_of(step, step.get("label", step.get("key", "")))
        if kind == "wait_for":
            self.seen = self.settled(needed=listed(step["wait_for"]) + expect)
            if shown:
                self.keep(self.seen, step.get("hold", HOLD))
        elif kind == "key":
            key, times = step["key"], step.get("times", 1)
            for count in range(1, times + 1):
                before = self.seen
                if len(key) == 1:
                    self.tmux.type(key)
                else:
                    self.tmux.press(tmux_key(key))
                if count == times and "watch" in step:
                    self.watch(
                        step["watch"], step.get("every", EVERY), expect, before=before, after=listed(step.get("after"))
                    )
                else:
                    self.seen = self.settled(before=before, needed=expect if count == times else ())
                    if shown:
                        self.keep(self.seen, step.get("hold", HOLD))
        elif kind == "type":
            each = step.get("each", EACH)
            for count, letter in enumerate(step["type"], 1):
                before = self.seen
                self.caption = self.caption_of(step, step["type"][:count])
                self.tmux.type(letter)
                self.seen = self.settled(before=before, needed=expect if count == len(step["type"]) else ())
                if shown:
                    self.keep(self.seen, each)
            if shown:
                self.seconds[-1] += step.get("hold", each) - each
        elif kind == "pause":
            if not self.shots:
                raise Fail("there is no frame yet that could stay longer.")
            self.seconds[-1] += step["pause"]
        elif kind == "watch":
            self.watch(step["watch"], step.get("every", EVERY), expect, before=None, after=listed(step.get("after")))


# ------------------------------------------------------------------ the run


def find_program(wanted: str | None) -> Path:
    if wanted:
        program = Path(wanted).resolve()
        if not program.is_file():
            raise Fail(f"There is no program at {program}.")
        return program
    choices = [REPO / "target" / "release" / "ssm-tui", REPO / "target" / "debug" / "ssm-tui"]
    built = [choice for choice in choices if choice.is_file()]
    if not built:
        raise Fail("ssm-tui is not built yet. Run `cargo build --release` first, or give --binary PATH.")
    newest = max(built, key=lambda choice: choice.stat().st_mtime)
    if newest != built[0]:
        print(
            f"Note: {built[0]} is older than {newest}.\n"
            f"      To record the newer one, run `cargo build --release` first, or give --binary {newest}"
        )
    return built[0]


def save_frames(folder: Path, pictures: list, shots: list[Shot], seconds: list[float], said: list) -> None:
    """Saves every frame as a PNG, with the capture it was drawn from. The
    caption is not in the capture: it is in index.txt."""
    folder.mkdir(parents=True, exist_ok=True)
    for old in folder.glob("frame-[0-9]*.*"):
        if old.suffix in (".png", ".txt"):
            old.unlink()
    lines = []
    for number, (picture, shot, time_shown, caption) in enumerate(zip(pictures, shots, seconds, said), 1):
        picture.save(folder / f"frame-{number:03}.png")
        (folder / f"frame-{number:03}.txt").write_text(shot.text + "\n", encoding="utf-8")
        cursor = "cursor at column {}, row {} ({})".format(*shot.cursor) if shot.cursor else "cursor hidden"
        under = "  caption: " + " | ".join(part for part in caption if part) if caption else ""
        lines.append(f"frame-{number:03}  {time_shown:5.2f} s  {cursor}{under}")
    (folder / "index.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")


def record(options: argparse.Namespace) -> None:
    scenario = load_scenario(Path(options.scenario))
    cols = options.cols or scenario.screen[0]
    rows = options.rows or scenario.screen[1]
    if not (20 <= cols <= 400 and 5 <= rows <= 200):
        raise Fail(f"A screen of {cols} x {rows} is not possible: 20 to 400 columns, 5 to 200 lines.")
    program = find_program(options.binary)
    stand_in = Path(options.stand_in).resolve()
    if not stand_in.is_file():
        raise Fail(f"The stand-in for AWS, {stand_in}, does not exist.")
    if not shutil.which("tmux"):
        raise Fail("tmux is not installed.")
    out = Path(options.out)
    if out.is_dir():
        raise Fail(f"{out} is a folder. Give the name of the GIF with --out, such as {out / 'demo.gif'}.")
    captions = scenario.show_keys or any("say" in step for step in scenario.steps)
    painter = Painter(cols, rows, options.font_size, captions)  # a missing font shows up now

    built = time.strftime("%Y-%m-%d %H:%M", time.localtime(program.stat().st_mtime))
    print(f"Recording {program} (built {built}), on a screen of {cols} x {rows}")
    scratch = Path(tempfile.mkdtemp(prefix="ssm-tui-demo-"))
    (scratch / "home").mkdir()
    port = options.port or free_port()
    env = safe_environment(port, scratch)
    tmux = Tmux(f"gif-demo-{os.getpid()}", env, scratch)
    player = Player(tmux, scenario.busy, scenario.show_keys)
    server = None
    try:
        server = start_stand_in(stand_in, port, scenario.stand_in_args, env, scratch)
        tmux.start([str(program), *scenario.program_args], cols, rows)
        player.play(scenario.steps)
    except Fail as problem:
        # Show what was on the screen, and the last requests the stand-in got.
        lines = [line.rstrip() for line in plain_text(tmux.last_screen).splitlines()]
        screen = "\n".join(lines).rstrip()
        said = last_lines(scratch / "stand-in.log")
        raise Fail(
            str(problem)
            + (f"\n\nThe screen at that moment:\n{screen}" if screen else "")
            + (f"\n\nThe last lines from the stand-in:\n{said}" if said else "")
        ) from None
    finally:
        tmux.stop()
        stop_process(server)
        shutil.rmtree(scratch, ignore_errors=True)

    # Two screens that look the same are one frame, also when their codes differ.
    frames, shots, seconds, said = [], [], [], []
    drawn = painter.frames(player.shots, player.captions)
    for frame, shot, time_shown, caption in zip(drawn, player.shots, player.seconds, player.captions):
        if frames and frames[-1].tobytes() == frame.tobytes():
            seconds[-1] += time_shown
        else:
            frames.append(frame)
            shots.append(shot)
            seconds.append(time_shown)
            said.append(caption)
    pictures = [painter.as_picture(frame) for frame in frames]
    hundredths = hundredths_of(seconds)

    glyphs = painter.glyphs
    grid = (painter.left, painter.top, glyphs.cell_w, glyphs.cell_h, cols, rows + painter.more_rows)
    # The GIF gets another name until the check has passed. So a run that
    # fails, or that you stop, leaves no half-written GIF, and an older GIF
    # stays as it was.
    unchecked = out.with_name(out.name + ".unchecked")
    try:
        out.parent.mkdir(parents=True, exist_ok=True)
        write_gif(unchecked, frames, hundredths, painter.colours, grid)
        check_gif(unchecked, pictures, hundredths)
        os.replace(unchecked, out)
        if options.frames_dir:
            save_frames(Path(options.frames_dir), pictures, shots, seconds, said)
    except OSError as problem:
        raise Fail(f"Could not write the result: {problem}") from None
    finally:
        try:
            unchecked.unlink()
        except OSError:
            pass

    size = out.stat().st_size
    print(f"Wrote {out}")
    print(f"  size      {painter.size[0]} x {painter.size[1]} pixels, {size / 1e6:.2f} MB ({size:,} bytes)")
    print(f"  frames    {len(frames)}")
    print(f"  duration  {sum(hundredths) / 100:.1f} seconds, then it starts again")
    how = f"{painter.shades} shades from paper to ink" + (", similar colours shared" if painter.nearest else "")
    print(f"  colours   {len(painter.colours)} ({how})")
    if options.frames_dir:
        print(f"  pictures  {options.frames_dir}: frame-NNN.png, frame-NNN.txt and index.txt")
    if size > 2_000_000:
        print("  That is more than 2 MB. A smaller --font-size or fewer steps make it smaller.")
    print(glyph_report(glyphs))


def glyph_report(glyphs: Glyphs) -> str:
    """Says which characters did not come from DejaVu Sans Mono, and how each was drawn."""
    lines = sum(1 for char in glyphs.shapes if 0x2500 <= ord(char) <= 0x257F)
    blocks = sum(1 for char in glyphs.shapes if 0x2580 <= ord(char) <= 0x259F)
    arrows = sorted(char for char in glyphs.shapes if 0x2190 <= ord(char) <= 0x2193)
    shapes = [f"{lines} different line characters", f"{blocks} block characters"]
    if arrows:
        shapes.append(f"the arrow{'s' * (len(arrows) != 1)} {' '.join(arrows)}")
    report = [f"Drawn as shapes: {', '.join(shapes[:-1])} and {shapes[-1]}."]
    dots = sorted(char for char in glyphs.notes if 0x2800 <= ord(char) <= 0x28FF)
    others = sorted(char for char in glyphs.notes if char not in dots)
    if not glyphs.notes:
        report.append("DejaVu Sans Mono has every other character on these screens.")
    else:
        report.append("Characters that DejaVu Sans Mono lacks:")
    if dots:
        report.append(f"  {len(dots)} Braille characters ({''.join(dots)}): drawn here as dots")
    for char in others:
        name = unicodedata.name(char, "no name")
        report.append(f"  U+{ord(char):04X} {char} {name}: {'; '.join(sorted(glyphs.notes[char]))}")
    return "\n".join(report)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Record the demo GIF of ssm-tui. All data comes from the stand-in for AWS, demo/mock_aws.py.",
    )
    add = parser.add_argument
    add(
        "--out",
        default=str(REPO / "docs" / "demo.gif"),
        metavar="FILE",
        help="the GIF to write (default: docs/demo.gif, the picture in README.md)",
    )
    add(
        "--binary",
        metavar="PATH",
        help="the ssm-tui to record (default: target/release/ssm-tui, then target/debug/ssm-tui)",
    )
    add(
        "--cols",
        type=int,
        metavar="N",
        help="width of the screen in characters (default: what the scenario asks for with SCREEN, else 110)",
    )
    add(
        "--rows",
        type=int,
        metavar="N",
        help="height of the screen in lines (default: what the scenario asks for with SCREEN, else 30)",
    )
    add(
        "--frames-dir",
        metavar="DIR",
        help="also save every frame here: as a PNG, and as the text with colour codes that it was drawn from",
    )
    add(
        "--font-size",
        type=int,
        default=15,
        metavar="N",
        help="size of the letters in pixels (default: 15, which makes the GIF about 1000 pixels wide)",
    )
    add(
        "--scenario",
        default=str(HERE / "demo_scenario.py"),
        metavar="FILE",
        help="the steps to play (default: demo/demo_scenario.py)",
    )
    add(
        "--stand-in",
        default=str(HERE / "mock_aws.py"),
        metavar="FILE",
        help="the stand-in for AWS (default: demo/mock_aws.py)",
    )
    add("--port", type=int, default=0, metavar="N", help="port for the stand-in (default: any free port)")
    options = parser.parse_args()
    if not 6 <= options.font_size <= 64:
        parser.error("--font-size must be 6 to 64")

    # `kill` and a closed terminal end the run the way Ctrl-c does, so that
    # tmux and the stand-in are stopped.
    for name, status in (("SIGTERM", 143), ("SIGHUP", 129)):
        if hasattr(signal, name):
            signal.signal(getattr(signal, name), lambda *_, status=status: sys.exit(status))
    try:
        record(options)
    except Fail as problem:
        sys.stdout.flush()  # so that the steps come before the problem
        print(f"record_demo.py: {problem}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        sys.stdout.flush()
        print("record_demo.py: stopped.", file=sys.stderr)
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
