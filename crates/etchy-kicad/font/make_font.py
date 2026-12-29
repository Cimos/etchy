#!/usr/bin/env python3
"""Turn the Newstroke glyph libraries into newstroke.txt.

    make_font.py FOLDER > newstroke.txt

FOLDER holds font.kicad_sym, symbol.kicad_sym and charlist_without_CJK.txt of
https://github.com/KiCad/kicad-source-mirror/tree/aaa4194c9911046c1205e165c645f37f51b129a9/tools/newstroke
whose README says "Released under CC0 licence".

Each line has a character's code in hex, where it starts and ends, and its strokes. A number is
one letter, counted from R, and a point is two. The base line is at 0 and Y points down. A
capital letter is 21 high.
"""

from hashlib import sha256
from itertools import zip_longest
from pathlib import Path
import re
import sys

HASHES = {
    "font.kicad_sym": "f1a714b7e1d78a7d62bd332d50edc41dd3cfa7d5b76638c26fcf95750259d867",
    "symbol.kicad_sym": "d8ffa0cefcc89f5b64681e368b2fe33e2eb33fc949204eeb14aa22fafa71a769",
    "charlist_without_CJK.txt": "3bda5970e1262eb24b150007829ca561739f5faaeea6c7946bed9d569d8cf4ec",
}
# How a letter before a glyph's name changes it: times X, times Y, and moved down by.
CHANGES = {
    "!": (-1, 1, 0), "-": (1, -1, -14), "=": (1, -1, -21), "~": (1, -1, -16),
    "+": (-1, -1, -14), "%": (-1, -1, -21), "*": (-1, -1, -16), "^": (1, 1, -13),
    "`": (-1, 1, -13), ".": (1, 1, 6), ",": (-1, 1, 6),
}
# KiCad 7 and 9 both draw this one with another glyph than the list says.
INSTEAD = {0x444: "PHI_SMALL_VAR"}
# KiCad 7 and 9 both draw this one lower than the glyph is.
LOWER = {0x7E: 11}
# KiCad 7 and 9 draw these in different ways, so etchy says that it has no shape for them.
LEFT_OUT = {0x238, 0x239, 0x1F98, 0x2298}


def parse(text):
    out, stack = [], []
    stack.append(out)
    for token in re.findall(r'"(?:\\.|[^"\\])*"|[()]|[^\s()]+', text):
        if token == "(":
            new = []
            stack[-1].append(new)
            stack.append(new)
        elif token == ")":
            stack.pop()
        else:
            stack[-1].append(token.strip('"').replace('\\"', '"'))
    return out[0]


def grid(x, y):
    """A point in the units of the font, which are 50 mil."""
    step = lambda mm: round(mm / 0.0254 - 0.1) // 50
    return step(float(x)), step(-float(y))


def find(node, name):
    return [n for n in node if isinstance(n, list) and n[0] == name]


def glyphs(text):
    out = {}
    for symbol in find(parse(text), "symbol"):
        strokes, pins = [], {"-": (0, 0)}
        for part in find(symbol, "symbol"):
            for line in find(part, "polyline"):
                strokes.append([grid(p[1], p[2]) for p in find(find(line, "pts")[0], "xy")])
            for pin in find(part, "pin"):
                at, name = grid(*find(pin, "at")[0][1:3]), find(pin, "name")[0][1]
                # The two without a name are where the glyph starts and ends.
                if name in ("~", ""):
                    name = "P" if at[0] <= 0 else "S"
                pins[name] = at
        out[re.sub(r"__.*$", "", symbol[1])] = (strokes, pins)
    return out


def change(point, how, by=(0, 0)):
    return point[0] * how[0] + by[0], point[1] * how[1] + how[2] + by[1]


def characters(lines, library):
    """Gives the code, the start, the end and the strokes. One without all its glyphs is left out."""
    code, chars, move = 0, {}, 0
    for line in lines:
        words = line.split("#")[0].split()
        if not words or words[0].startswith("//") or words[0] == "font":
            continue
        if words[0] == "startchar":
            code = int(words[1]) - 1
        elif words[0] == "skipcodes":
            code += int(words[1])
        else:
            if words[0] not in ("+|", "+)"):
                code, move = code + 1, 0
                chars[code] = [None, []]
            entry = chars.get(code)
            is_wide = words[0] in ("+w", "+p")
            names = [INSTEAD.get(code, words[1])] + words[2::2]
            places = [None] + words[3::2]
            pick = lambda n: (n[1:], CHANGES[n[0]]) if n[0] in CHANGES else (n, (1, 1, 0))
            base, how = pick(names[0])
            if entry is None or any(pick(n)[0] not in library for n in names):
                chars[code] = None
                continue
            start = lambda n: library[n][1].get("P", (0, 0))[0]
            end = lambda n: library[n][1].get("S", (0, 0))[0]
            if move:
                move -= start(base)
            for n, (name, place) in enumerate(zip_longest(names, places)):
                own, own_how = pick(name)
                by = (move, 0)
                if n and place:
                    # One name alone is a pin that both have.
                    a, _, b = place.partition("=")
                    b = b or a
                    a = change(library[base][1][a], how)
                    b = change(library[own][1][b], own_how)
                    by = (move + a[0] - b[0], a[1] - b[1])
                if n == 0 or is_wide:
                    ends = sorted([start(own) * own_how[0] + by[0], end(own) * own_how[0] + by[0]])
                    old = entry[0]
                    if old is None or old[0] == old[1]:
                        entry[0] = ends
                    elif ends[0] != ends[1]:
                        entry[0] = [min(old[0], ends[0]), max(old[1], ends[1])]
                for stroke in library[own][0]:
                    entry[1].append([change(p, own_how, by) for p in stroke])
            move += end(base)
    return {code: char for code, char in chars.items() if char and code not in LEFT_OUT}


def letter(number):
    code = number + ord("R")
    assert 33 <= code <= 126, number
    return chr(code)


def main():
    folder, texts = Path(sys.argv[1]), {}
    for name, expected in HASHES.items():
        data = (folder / name).read_bytes()
        assert sha256(data).hexdigest() == expected, f"{name} is another version"
        texts[name] = data.decode("utf-8")
    # One glyph is in both. Its strokes come from the font, and its pins from both.
    symbols, letters = glyphs(texts["symbol.kicad_sym"]), glyphs(texts["font.kicad_sym"])
    library = symbols | letters
    for name in symbols.keys() & letters.keys():
        library[name] = (letters[name][0], symbols[name][1] | letters[name][1])
    chars = characters(texts["charlist_without_CJK.txt"].splitlines(), library)
    for code, ((left, right), strokes) in sorted(chars.items()):
        strokes = [[(x, y + LOWER.get(code, 0)) for x, y in s] for s in strokes]
        lines = ("".join(letter(x) + letter(y) for x, y in s) for s in strokes if s)
        print(f"{code:X} {letter(left)}{letter(right)}", *lines)


if __name__ == "__main__":
    main()
