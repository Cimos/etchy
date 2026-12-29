#!/usr/bin/env python3
"""Write the boards that test how lines, shapes and tracks are drawn.

`shapes.kicad_pcb` is made up: every shape but curves on the board, and in a footprint on each side that
is turned by an odd angle. `mad_rp2040_shapes.kicad_pcb` is the public Mad_RP2040 v0.0.1 board
without its pads, vias, zones and texts, so that KiCad plots shapes and tracks only.
"""

from itertools import count
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent.parent
ids = count(1)


def uid() -> str:
    return f'(tstamp 90000000-0000-0000-0000-{next(ids):012d})'


def shapes(prefix: str, layer: str, x: float, y: float) -> list[str]:
    def pt(name: str, dx: float, dy: float) -> str:
        return f"({name} {x + dx:g} {y + dy:g})"

    def pen(width: float) -> str:
        return f"(stroke (width {width}) (type solid))"

    end = f'(layer "{layer}") {uid()})'
    corners = " ".join(pt("xy", *p) for p in [(12, 0), (14, 0.5), (13.5, 2), (13, 1), (12, 1.5)])
    return [
        f'({prefix}_line {pt("start", 0, 0)} {pt("end", 2, 1)} {pen(0.2)} {end}',
        f'({prefix}_arc {pt("start", 3, 0)} {pt("mid", 4, 1)} {pt("end", 5, 0)} {pen(0.15)} {end}',
        f'({prefix}_arc {pt("start", 5, 3)} {pt("mid", 4, 2.2)} {pt("end", 3, 2)} {pen(0.3)} {end}',
        f'({prefix}_circle {pt("center", 7, 1)} {pt("end", 7.8, 1.2)} {pen(0.12)} (fill none) {end}',
        f'({prefix}_circle {pt("center", 7, 3.5)} {pt("end", 7.5, 3.5)} {pen(0.1)} (fill solid) {end}',
        f'({prefix}_rect {pt("start", 9, 0)} {pt("end", 11, 1)} {pen(0.2)} (fill none) {end}',
        f'({prefix}_rect {pt("start", 11, 3)} {pt("end", 9, 2)} {pen(0.1)} (fill solid) {end}',
        f'({prefix}_poly (pts {corners}) {pen(0.1)} (fill solid) {end}',
    ]


def curves() -> str:
    """KiCad plots a curve as a few straight lines, so these are on a board of their own."""
    parts = [HEAD]
    for layer, points in [
        ("F.Cu", "(xy 0 4) (xy 1 7) (xy 3 1) (xy 4 5)"),
        ("B.Cu", "(xy 0 0) (xy 8 0) (xy 8 6) (xy 0 6)"),
    ]:
        pen = "(stroke (width 0.15) (type solid))"
        parts.append(f'  (gr_curve (pts {points}) {pen} (layer "{layer}") {uid()})')
    return "\n".join(parts) + "\n)\n"


def pads(side: str, openings: str = "", more_fields: str = "") -> list[str]:
    """One of each form of pad, in rows, in a footprint on this side."""
    top = f'"{side}.Cu"'
    ring = '"*.Cu"'
    poly = "(pts (xy 0.5 0.2) (xy 1.6 0.4) (xy 1.2 1.1))"
    primitives = " ".join([
        f"(gr_poly {poly} (width 0.1) (fill yes))",
        "(gr_line (start 0 0) (end -1.4 0.9) (width 0.2))",
        "(gr_arc (start -1 -0.4) (mid -0.4 -1.1) (end 0.4 -1) (width 0.15))",
        "(gr_circle (center 1.2 -0.9) (end 1.5 -0.9) (width 0) (fill yes))",
        "(gr_rect (start -1.6 -1.2) (end -1.2 -0.8) (width 0.1) (fill none))",
    ])
    rows = [
        ("smd", "circle", "(size 1.2 1.2)", top, "", 10),
        ("smd", "oval", "(size 2 1)", top, "", 20),
        ("smd", "oval", "(size 0.8 2)", top, "", 200),
        ("smd", "rect", "(size 1.6 0.9)", top, "", 77.7),
        ("connect", "roundrect", "(size 2 1.2)", top, "(roundrect_rratio 0.25)", 0),
        ("smd", "roundrect", "(size 1 2)", top, "(roundrect_rratio 0.5)", 45),
        ("smd", "roundrect", "(size 2 1.4)", top, "(roundrect_rratio 0.2) (chamfer_ratio 0.3) (chamfer top_left bottom_right)", 30),
        ("smd", "roundrect", "(size 1.4 2)", top, "(roundrect_rratio 0) (chamfer_ratio 0.25) (chamfer top_right)", 300),
        ("smd", "trapezoid", "(size 1.8 1.2) (rect_delta 0.6 0)", top, "", 15),
        ("smd", "trapezoid", "(size 1.8 1.2) (rect_delta 0 0.5)", top, "", 105),
        ("smd", "custom", "(size 0.6 0.6)", top, f"(options (clearance outline) (anchor circle)) (primitives {primitives})", 25),
        ("smd", "custom", "(size 0.8 0.5)", top, f"(options (clearance outline) (anchor rect)) (primitives {primitives})", 250),
        ("thru_hole", "circle", "(size 1.8 1.8) (drill 0.9)", ring, "", 0),
        ("thru_hole", "rect", "(size 1.8 1.4) (drill 0.8 (offset 0.3 0.1))", ring, "", 35),
        ("thru_hole", "oval", "(size 2.2 1.4) (drill oval 1.4 0.7)", ring, "", 65),
        ("thru_hole", "circle", "(size 1.5 1.5) (drill 0.7)", '"F&B.Cu"', "", 0),
        ("np_thru_hole", "circle", "(size 1.1 1.1) (drill 1.1)", ring, "", 0),
        ("np_thru_hole", "circle", "(size 1.9 1.9) (drill 1)", ring, "", 0),
        ("np_thru_hole", "oval", "(size 2 1) (drill oval 2 1)", ring, "", 50),
    ]
    out = []
    for n, (sort, shape, size, layers, more, turn) in enumerate(rows):
        at = f"(at {4 * (n % 5) - 8} {4 * (n // 5) - 6} {turn})"
        own = layers + (openings.replace("?", "*" if "Cu" in layers and "hole" in sort else side) if openings else "")
        fields = f"{more} {more_fields}".strip()
        out.append(f'(pad "{n}" {sort} {shape} {at} {size} (layers {own}) {fields} {uid()})')
    return out


def pad_board() -> str:
    parts = [HEAD.replace('    (31 "B.Cu"', '    (1 "In1.Cu" signal)\n    (2 "In2.Cu" power)\n    (31 "B.Cu"')]
    for name, side, at in [("front", "F", "40 40 0"), ("turned", "F", "70 40 33.3"), ("back", "B", "40 70 285.5")]:
        lines = "\n    ".join(pads(side))
        parts.append(f'  (footprint "etchy:{name}" (layer "{side}.Cu") {uid()} (at {at})\n    {lines}\n  )')
    parts += [
        f'  (via (at 60 60) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 1) {uid()})',
        f'  (via blind (at 62 60) (size 0.7) (drill 0.3) (layers "B.Cu" "In2.Cu") (net 1) {uid()})',
        f'  (via micro (at 64 60) (size 0.5) (drill 0.2) (layers "F.Cu" "In1.Cu") (net 1) {uid()})',
    ]
    return "\n".join(parts) + "\n)\n"


def kicad9(board: str) -> str:
    """The same board as KiCad 9 writes it."""
    for old, new in [
        ("(version 20221018) (generator pcbnew)", '(version 20241229) (generator "pcbnew") (generator_version "9.0")'),
        ('(31 "B.Cu" signal)', '(2 "B.Cu" signal)'),
        ('(1 "In1.Cu" signal)', '(4 "In1.Cu" signal)'),
        ('(2 "In2.Cu" power)', '(6 "In2.Cu" power)'),
        (" (tstamp ", " (uuid "),
        (" unlocked) (layer", ") (unlocked yes) (layer"),
    ]:
        board = board.replace(old, new)
    return board


def opening_board() -> str:
    """Pads with openings in the mask and paste. Their sizes come from the board, the footprint
    and the pad."""
    setup = "(setup (pad_to_mask_clearance 0.05) (pad_to_paste_clearance -0.02) (pad_to_paste_clearance_ratio -0.05))"
    parts = [HEAD.replace("(setup (pad_to_mask_clearance 0))", setup)]
    layers = ' "?.Mask" "?.Paste"'
    own = "(solder_mask_margin 0.1) (solder_paste_margin -0.08) (solder_paste_ratio -0.1)"
    for name, side, at, fields, pad in [
        ("board", "F", "40 40 0", "", ""),
        ("footprint", "F", "70 40 33.3", own, ""),
        ("pad", "B", "40 70 285.5", own, "(solder_mask_margin -0.07) (solder_paste_margin 0.04) (solder_paste_margin_ratio 0.03)"),
    ]:
        lines = "\n    ".join(pads(side, layers, pad))
        parts.append(f'  (footprint "etchy:{name}" (layer "{side}.Cu") {uid()} (at {at})\n    {fields}\n    {lines}')
        # On the mask or paste only, where the size is what it says.
        parts.append(f'    (pad "" smd rect (at -8 12) (size 1 2) (layers "{side}.Mask") {uid()})')
        parts.append(f'    (pad "" smd circle (at -4 12) (size 1 1) (layers "{side}.Paste") {uid()})\n  )')
    parts.append(f'  (via (at 60 60) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 1) {uid()})')
    return "\n".join(parts) + "\n)\n"


def web_board() -> str:
    """Pads whose openings leave little or no mask between them."""
    setup = "(setup (pad_to_mask_clearance 0) (solder_mask_min_width 0.2))"
    parts = [HEAD.replace("(setup (pad_to_mask_clearance 0))", setup)]
    row = [(1, 0.05), (2.05, 0.15), (3.2, 0.19), (4.39, 0.21), (5.6, 0.4), (7, 1)]
    out = [f'(pad "{n}" smd rect (at {x:g} 0) (size 1 2) (layers "F.Cu" "F.Mask") {uid()})' for n, (x, _) in enumerate(row)]
    round_ = [(0, 5), (1.1, 5), (0.5, 6.05), (4, 5), (5.15, 5.3)]
    out += [f'(pad "" smd circle (at {x} {y}) (size 1 1) (layers "F.Cu" "F.Mask") {uid()})' for x, y in round_]
    lines = "\n    ".join(out)
    parts.append(f'  (footprint "etchy:webs" (layer "F.Cu") {uid()} (at 20 20 20)\n    {lines}\n  )')
    return "\n".join(parts) + "\n)\n"


def texts(prefix: str, layer: str, x: float, y: float) -> list[str]:
    """One text for each rule: where it is held, how it is written, and what is in it."""
    out = []
    mirror = "mirror" if layer.startswith("B.") else ""

    def add(text: str, dx: float, dy: float, turn: float = 0, size: str = "1.5 1.5", pen: str = "0.2",
            font: str = "", justify: str = "") -> None:
        justify = f"{justify} {mirror}".strip()
        justify = f" (justify {justify})" if justify else ""
        thickness = f" (thickness {pen})" if pen else ""
        effects = f"(effects (font (size {size}){thickness}{font}){justify})"
        head = f"({prefix}_text {'user ' if prefix == 'fp' else ''}"
        # KiCad 7 writes the word after the angle.
        free = " unlocked" if prefix == "fp" and dy == 8 else ""
        out.append(f'{head}"{text}" (at {x + dx:g} {y + dy:g} {turn:g}{free}) (layer "{layer}") {uid()} {effects})')

    for n, across in enumerate(["left", "", "right"]):
        for m, down in enumerate(["top", "", "bottom"]):
            add(f"Eg{n}{m}", 8 * n, 4 * m, justify=f"{across} {down}".strip())
    add("two\\nlines gj", 0, 14, justify="left top")
    add("three\\nlines\\nof it", 10, 14)
    add("end\\n", 22, 18)
    add("end\\n\\n", 27, 18, justify="bottom")
    add("in\\nright", 20, 14, justify="right bottom")
    add("wide W", 0, 22, size="1 2")
    add("tall T", 9, 22, size="2 1", pen="0.12")
    add("Tilt", 16, 22, font=" italic")
    add("Bold", 22, 22, pen="0.3", font=" bold")
    add("thick", 0, 38, pen="0.9")
    add("a{slash}b{lt}c", 8, 38)
    add("up_{side~{X}}", 18, 38, font=" italic")
    add("own", 34, 26, pen="")
    add("own", 34, 30, size="1 2", pen="", font=" bold")
    add("turned", 0, 27, turn=30)
    add("over", 8, 27, turn=135, justify="left")
    add("around", 14, 27, turn=-90)
    for n, angle in enumerate([90, 91, 180, 270, 271]):
        add(f"r{angle}", 32, 4 * n, turn=angle, justify="left")
    add("a~{BAR}b", 0, 34)
    add("x_{12}y", 8, 34)
    add("x^{3}y", 14, 34)
    add("\\u00b5\\u03a9 \\u00b10.5 \\u00e9\\u00c4\\u0416".encode().decode("unicode_escape"), 22, 34)
    return out


def font_board() -> str:
    """Every character that etchy has a shape for, 64 to a line."""
    data = (ROOT / "../../../crates/etchy-kicad/font/newstroke.txt").read_text(encoding="utf-8")
    codes = [int(line.split(" ")[0], 16) for line in data.splitlines()]
    # These mean something in a text, or in the file.
    codes = [c for c in codes if chr(c) not in '~^_{}$"\\\\']
    parts = [HEAD]
    for n in range(0, len(codes), 64):
        text = "".join(map(chr, codes[n:n + 64]))
        effects = "(effects (font (size 1 1) (thickness 0.1)) (justify left))"
        parts.append(f'  (gr_text "{text}" (at 10 {10 + n // 32} 0) (layer "F.SilkS") {uid()} {effects})')
    # Those that mean something, tabs, and marks that never end.
    odd = ["~ ^ _ { } $", "A{tab}V", "ABCD{tab}V", "A{tab}{tab}V", "A B C{tab}V", "x_{A}{tab}V", "V^{A{tab}V}", "V{tab}",
           "A~{ab", "x^{a", "x_{ab c", "A~{}B", "q~{V^{V}", "~{V{V}V}", "~{V~{V}", "^{V_{V}", "V}V", "~{V}V}", "~{ }V"]
    for n, text in enumerate(odd):
        for m, across in enumerate([" (justify left)", "", " (justify right mirror)"]):
            effects = f"(effects (font (size 1 1.2) (thickness 0.1)){across})"
            parts.append(f'  (gr_text "{text}" (at {30 + 40 * m} {100 + 3 * n} 0) (layer "F.SilkS") {uid()} {effects})')
    return "\n".join(parts) + "\n)\n"


def cut_out_board() -> str:
    """Text that is cut out of an area, on the board and in footprints on both sides."""
    parts = [HEAD]
    texts = [("Ag8", 0, "2 2", 0.2, ""), ("Ag8", 30, "2 2", 0.2, ""), ("Ag8", 0, "1 2", 0.2, ""), ("Ag8", 0, "2 1", 0.24, ""),
             ("Ag8", 0, "1 1", 0.25, "left bottom"), ("Ag8", -77, "2 2", 0.5, "right mirror"), ("two\\nlines", 45, "1.5 1.5", 0.2, ""),
             ("a~{BAR}_{x}", 0, "1.5 1.5", 0.2, ""), ("...", 0, "2 2", 0.1, ""), ("Ag8", 180, "2 2", 0.2, "top")]
    for n, (text, turn, size, pen, across) in enumerate(texts):
        across = f" (justify {across})" if across else ""
        effects = f"(effects (font (size {size}) (thickness {pen})){across})"
        at = f"(at {20 + n % 4 * 20} {20 + n // 4 * 15} {turn})"
        parts.append(f'  (gr_text "{text}" {at} (layer "F.SilkS" knockout) {uid()} {effects})')
    for name, side, at in [("front", "F", "20 70 33"), ("back", "B", "60 70 200")]:
        mirror = " (justify mirror)" if side == "B" else ""
        text = (f'(fp_text user "Ag8" (at 3 2 80) (layer "{side}.SilkS" knockout) {uid()} '
                f'(effects (font (size 2 2) (thickness 0.3)){mirror}))')
        parts.append(f'  (footprint "etchy:{name}" (layer "{side}.Cu") {uid()} (at {at})\n    {text}\n  )')
    return "\n".join(parts) + "\n)\n"


def text_board() -> str:
    parts = [HEAD]
    for n, layer in enumerate(["F.SilkS", "B.SilkS"]):
        parts += ["  " + t for t in texts("gr", layer, 10 + 40 * n, 10)]
    for name, side, at in [("front", "F", "110 30 33.3"), ("back", "B", "160 30 285.5"), ("half", "B", "40 80 180")]:
        lines = "\n    ".join(texts("fp", f"{side}.Cu", -10, -10))
        parts.append(f'  (footprint "etchy:{name}" (layer "{side}.Cu") {uid()} (at {at})\n    {lines}\n  )')
    return "\n".join(parts) + "\n)\n"


def footprint(name: str, side: str, at: str, x: float) -> str:
    body = shapes("fp", f"{side}.SilkS", x, -2) + shapes("fp", f"{side}.Cu", x, 4)
    lines = "\n    ".join(body)
    return f'  (footprint "etchy:{name}" (layer "{side}.Cu") {uid()} (at {at})\n    {lines}\n  )'


HEAD = """(kicad_pcb (version 20221018) (generator pcbnew)
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (34 "B.Paste" user)
    (35 "F.Paste" user)
    (36 "B.SilkS" user "B.Silkscreen")
    (37 "F.SilkS" user "F.Silkscreen")
    (38 "B.Mask" user)
    (39 "F.Mask" user)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "signal")"""


def made_up() -> str:
    parts = [HEAD]
    for n, layer in enumerate(["F.Cu", "B.Cu", "F.Mask", "B.Paste", "F.SilkS", "Edge.Cuts"]):
        parts += ["  " + s for s in shapes("gr", layer, 10 + 20 * (n % 3), 10 + 12 * (n // 3))]
    parts += [
        footprint("front", "F", "30 60 33.3", -6),
        footprint("back", "B", "70 60 285.5", -6),
        footprint("turned_back", "B", "30 90 180", -6),
        f'  (segment (start 10 40) (end 15 40) (width 0.5) (layer "F.Cu") (net 1) {uid()})',
        f'  (arc (start 15 40) (mid 17.5 41) (end 18 43) (width 0.25) (layer "B.Cu") (net 1) {uid()})',
    ]
    return "\n".join(parts) + "\n)\n"


def reduced() -> str:
    """Leave out the records, by brackets, that are not a shape or a track."""
    drop = ("pad", "via", "zone", "gr_text", "fp_text", "property", "model", "dimension")
    text = (ROOT / "mad_rp2040/new/Mad_RP2040.kicad_pcb").read_text(encoding="utf-8")
    out, at, token = [], 0, re.compile(r'"(?:\\.|[^"\\])*"|[()]')
    depth, skip = 0, None
    for m in token.finditer(text):
        if m.group() == "(":
            head = re.match(r"\((\w+)", text[m.start():m.start() + 40])
            # In a footprint or on the board, and not a setting with the same name.
            if skip is None and depth in (1, 2) and head and head.group(1) in drop:
                out.append(text[at:m.start()].rstrip())
                skip = depth
            depth += 1
        elif m.group() == ")":
            depth -= 1
            if skip == depth:
                skip, at = None, m.end()
    return "".join(out) + text[at:]


if __name__ == "__main__":
    folder = ROOT / "fixtures"
    (folder / "kicad7/shapes.kicad_pcb").write_text(made_up(), encoding="utf-8")
    (folder / "kicad7/curves.kicad_pcb").write_text(curves(), encoding="utf-8")
    (folder / "kicad7/pads.kicad_pcb").write_text(pad_board(), encoding="utf-8")
    (folder / "kicad9").mkdir(exist_ok=True)
    for name, board in [("openings", opening_board()), ("webs", web_board()), ("texts", text_board()), ("font", font_board()),
                        ("cut_out", cut_out_board())]:
        (folder / f"kicad7/{name}.kicad_pcb").write_text(board, encoding="utf-8")
        newer = kicad9(board)
        if name == "openings":
            # KiCad 9 says for each via if the mask covers it.
            vias = "".join(
                f'  (via (at {62 + 2 * n} 60) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (tenting {which}) (net 1) '
                f'(uuid 90000000-0000-0000-0001-{n:012d}))\n'
                for n, which in enumerate(["none", "front", "back", "front back"])
            )
            newer = newer.removesuffix(")\n") + vias + ")\n"
        (folder / f"kicad9/{name}.kicad_pcb").write_text(newer, encoding="utf-8")
    (folder / "kicad9/mad_rp2040_shapes.kicad_pcb").write_text(reduced(), encoding="utf-8")
