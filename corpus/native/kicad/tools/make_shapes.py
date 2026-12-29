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
    text = (ROOT / "mad_rp2040/new/Mad_RP2040.kicad_pcb").read_text(encoding="utf-8")
    drop = ("pad", "via", "zone", "gr_text", "fp_text", "property", "model", "dimension")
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
    (folder / "kicad9").mkdir(exist_ok=True)
    (folder / "kicad9/mad_rp2040_shapes.kicad_pcb").write_text(reduced(), encoding="utf-8")
