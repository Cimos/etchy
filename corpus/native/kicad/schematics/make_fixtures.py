#!/usr/bin/env python3
"""Writes the small KiCad schematics used by the real-KiCad tests.

Each case is a base design and the same design with one edit. The expected
result of each case is written by hand in its expected.txt, from the edit below
and not from etchy's output. This script never touches those files.

Run from anywhere: python3 make_fixtures.py [output folder]
"""
import copy
import sys
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPACE = uuid.UUID("6f1f0d1e-0000-4000-8000-000000000000")

# Library symbols: units, each a list of (number, name, x, y). A pin's free end
# is at x, y from the middle of the symbol, with y pointing up.
SYMBOLS = {
    "R": [[("1", "", 0, 2.54), ("2", "", 0, -2.54)]],
    "C": [[("1", "", 0, 2.54), ("2", "", 0, -2.54)]],
    "IMU": [[("1", "VDD", -10.16, 5.08), ("2", "GND", -10.16, -5.08),
             ("3", "SCK", 10.16, 5.08), ("4", "INT", 10.16, -5.08)]],
    "IMU_B": [[("1", "VDD", -10.16, 5.08), ("2", "GND", -10.16, -5.08),
               ("3", "CLK", 10.16, 5.08), ("4", "INT", 10.16, -5.08)]],
    "TWIN": [[("1", "A", 0, 2.54), ("1", "A2", 0, -2.54)]],
    "DUAL": [[("1", "OUTA", 0, 2.54), ("2", "INA", 0, -2.54)],
             [("3", "OUTB", 0, 2.54), ("4", "INB", 0, -2.54)]],
    "HOLE": [[]],
}


def uid(text):
    return str(uuid.uuid5(SPACE, text))


def text(value):
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def yes(value):
    return "yes" if value else "no"


def part(ref, symbol, value, nets, **more):
    """`nets` holds the net on each pin in order; None leaves the pin open with a
    no-connect mark, and False leaves it open with no mark."""
    return dict(ref=ref, symbol=symbol, value=value, nets=nets, key=ref, unit=1,
                footprint="", fields={}, again={}, private={}, dnp=False, on_board=True, sim=True, at=None,
                variants={}, sheet_refs=None) | more


def sheet(name, file, parts, sheets=(), **more):
    return dict(name=name, file=file, parts=parts, sheets=list(sheets), key=name,
                write=True, pin_types={}, areas=[], variables={}) | more


def write_symbol_library(out, pin_types):
    out.append("\t(lib_symbols")
    for name, units in SYMBOLS.items():
        out.append(f'\t\t(symbol "test:{name}" (exclude_from_sim no) (in_bom yes) (on_board yes)')
        for prop, value in (("Reference", name[0]), ("Value", name), ("Footprint", ""),
                            ("Datasheet", ""), ("Description", "")):
            out.append(f'\t\t\t(property "{prop}" "{value}" (at 0 0 0) (effects (font (size 1.27 1.27))))')
        for i, pins in enumerate(units, 1):
            out.append(f'\t\t\t(symbol "{name}_{i}_1"')
            for number, pin, x, y in pins:
                angle = (0 if x < 0 else 180) if x else (270 if y > 0 else 90)
                out.append(f'\t\t\t\t(pin {pin_types.get((name, number), "passive")} line (at {x} {y} {angle}) (length 1.27)'
                           f' (name "{pin}" (effects (font (size 1.27 1.27))))'
                           f' (number "{number}" (effects (font (size 1.27 1.27)))))')
            out.append("\t\t\t)")
        out.append("\t\t\t(embedded_fonts no)\n\t\t)")
    out.append("\t)")


def write_part(out, p, project, paths, spot):
    x, y = p["at"] or spot
    key = p["key"] if p["unit"] == 1 else f"{p['key']}#{p['unit']}"
    out.append(f'\t(symbol (lib_id "test:{p["symbol"]}") (at {x} {y} 0) (unit {p["unit"]})')
    out.append(f'\t\t(exclude_from_sim {yes(not p["sim"])}) (in_bom yes) (on_board {yes(p["on_board"])}) (dnp {yes(p["dnp"])})')
    out.append(f'\t\t(uuid "{uid("part " + key)}")')
    fields = {"Reference": p["ref"], "Value": p["value"], "Footprint": p["footprint"],
              "Datasheet": "", "Description": ""} | p["fields"]
    for name, value in fields.items():
        out.append(f'\t\t(property {text(name)} {text(value)} (at {x} {y} 0) (effects (font (size 1.27 1.27))))')
    for name, value in p["again"].items():  # A second field with the same name.
        out.append(f'\t\t(property {text(name)} {text(value)} (at {x} {y} 0) (effects (font (size 1.27 1.27))))')
    for name, value in p["private"].items():
        out.append(f'\t\t(property private {text(name)} {text(value)} (at {x} {y} 0) (effects (font (size 1.27 1.27))))')
    out.append(f'\t\t(instances (project {text(project)}')
    for path in paths:
        ref = (p["sheet_refs"] or {}).get(path, p["ref"])
        out.append(f'\t\t\t(path "{path}" (reference {text(ref)}) (unit {p["unit"]})')
        for name, change in p["variants"].items():
            inner = "".join(
                f" ({f} {yes(v)})" if f in ("dnp", "on_board") else f" (field (name {text(f)}) (value {text(v)}))"
                for f, v in change.items())
            out.append(f'\t\t\t\t(variant (name {text(name)}){inner})')
        out.append("\t\t\t)")
    out.append("\t\t))\n\t)")
    pins = SYMBOLS[p["symbol"]][p["unit"] - 1]
    for (number, _, px, py), net in zip(pins, p["nets"], strict=True):
        ex, ey = round(x + px, 2), round(y - py, 2)
        name = uid(f"net {key} {number} {py}")
        if net is None:
            out.append(f'\t(no_connect (at {ex} {ey}) (uuid "{name}"))')
        elif net:
            kind = "label" if net.startswith("~") else "global_label"
            shape = "" if kind == "label" else " (shape passive)"
            out.append(f'\t({kind} {text(net.lstrip("~"))}{shape} (at {ex} {ey} 0)'
                       f' (effects (font (size 1.27 1.27))) (uuid "{name}"))')


def write_sheet(folder, sh, project, root, paths, version, seen):
    """`paths` are all the places this file is used."""
    out = [f'(kicad_sch (version {version[0]}) (generator "eeschema") (generator_version "{version[1]}")',
           f'\t(uuid "{root if len(paths[0]) == 37 else uid("file " + sh["file"])}")', '\t(paper "A4")']
    write_symbol_library(out, sh["pin_types"])
    for i, p in enumerate(sh["parts"]):
        write_part(out, p, project, paths, (50.8 + 38.1 * (i % 5), 50.8 + 25.4 * (i // 5)))
    for i, (x1, y1, x2, y2) in enumerate(sh["areas"]):
        corners = " ".join(f"(xy {x} {y})" for x, y in ((x1, y1), (x2, y1), (x2, y2), (x1, y2), (x1, y1)))
        out.append('\t(rule_area (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp yes)')
        out.append(f'\t\t(polyline (pts {corners}) (stroke (width 0) (type solid)) (fill (type none))'
                   f' (uuid "{uid(f"area {i}")}")))')
    children = {}
    for i, child in enumerate(sh["sheets"]):
        x, y = 50.8 + 38.1 * i, 152.4
        cid = uid("sheet " + child["key"])
        out.append(f'\t(sheet (at {x} {y}) (size 25.4 12.7) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)')
        out.append(f'\t\t(stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{cid}")')
        out.append(f'\t\t(property "Sheetname" {text(child["name"])} (at {x} {y} 0) (effects (font (size 1.27 1.27))))')
        out.append(f'\t\t(property "Sheetfile" {text(child["file"])} (at {x} {y} 0) (effects (font (size 1.27 1.27))))')
        out.append(f'\t\t(instances (project {text(project)}')
        for n, path in enumerate(paths):
            out.append(f'\t\t\t(path "{path}" (page "{i + n + 2}"))')
        out.append("\t\t))\n\t)")
        children.setdefault(child["file"], (child, []))[1].extend(f"{path}/{cid}" for path in paths)
    if len(paths[0]) == 37:
        out.append('\t(sheet_instances (path "/" (page "1")))')
    out.append("\t(embedded_fonts no)\n)\n")
    if sh["write"]:
        target = folder / sh["file"]
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("\n".join(out), encoding="utf-8", newline="\n")
    for child, child_paths in children.values():
        write_sheet(folder, child, project, root, child_paths, version, seen)


def write_design(folder, root_sheet, version=("20250114", "9.0"), variants=None):
    folder.mkdir(parents=True, exist_ok=True)
    project = Path(root_sheet["file"]).stem
    root = uid("root")
    write_sheet(folder, root_sheet, project, root, ["/" + root], version, set())
    names = ", ".join(f'{{ "description": "", "name": "{v}" }}' for v in variants or [])
    extra = f', "variants": [{names}]' if variants is not None else ""
    texts = ", ".join(f'{text(n)}: {text(v)}' for n, v in root_sheet["variables"].items())
    texts = f', "text_variables": {{ {texts} }}' if texts else ""
    (folder / f"{project}.kicad_pro").write_text(
        '{ "meta": { "filename": "%s.kicad_pro", "version": 3 }, "schematic": { "legacy_lib_dir": ""%s }%s }\n'
        % (project, extra, texts), encoding="utf-8", newline="\n")


def base():
    """A sensor, its supply capacitor and two resistors."""
    return sheet("main", "main.kicad_sch", [
        part("U1", "IMU", "ICM-1", ["3V3", "GND", "SCK", "INT"]),
        part("C1", "C", "100n", ["3V3", "GND"]),
        part("R1", "R", "10k", ["3V3", "INT"]),
        part("R2", "R", "33R", ["SCK", "SCK_MCU"]),
        part("R3", "R", "1k", ["SCK_MCU", "GND"]),
    ])


def with_sub_sheet(file="psu.kicad_sch"):
    root = base()
    root["sheets"].append(sheet("psu", file, [
        part("C2", "C", "10u", ["3V3", "GND"]),
        part("R4", "R", "100k", ["3V3", "PGOOD"]),
        part("R5", "R", "47k", ["PGOOD", "GND"]),
    ]))
    return root


def find(sh, ref):
    for p in sh["parts"]:
        if p["ref"] == ref:
            return p
    for child in sh["sheets"]:
        if (p := find(child, ref)):
            return p
    return None


CASES = {}


def case(name, start=base, **options):
    """Registers a function that edits the new revision in place."""
    def add(edit):
        old = start()
        new = copy.deepcopy(old)
        edit(new)
        CASES[name] = (old, new, options)
        return edit
    return add


@case("value")
def _(d):
    find(d, "R1")["value"] = "100k"


@case("pin-moved")
def _(d):
    find(d, "R1")["nets"][0] = "GND"


@case("rename")
def _(d):
    for p in d["parts"]:
        p["nets"] = ["SPI_SCK" if n == "SCK" else n for n in p["nets"]]


@case("rename-hides-move")
def _(d):
    # SCK_MCU has two pins. One moves to 3V3 and the net gets another name.
    find(d, "R2")["nets"][1] = "CLK_MCU"
    find(d, "R3")["nets"][0] = "3V3"


@case("re-annotated")
def _(d):
    for old, new in {"R1": "R103", "R2": "R101", "R3": "R102", "C1": "C101", "U1": "U101"}.items():
        find(d, old)["ref"] = new


@case("link-added")
def _(d):
    d["parts"].append(part("R9", "R", "0R", ["SCK_MCU", "INT"]))


@case("replaced-one-pin-wrong")
def _(d):
    # U1 becomes U2, with pin 4 on SCK_MCU where it was on INT.
    u = find(d, "U1")
    u["ref"] = u["key"] = "U2"
    u["nets"][3] = "SCK_MCU"


@case("sub-sheet", with_sub_sheet)
def _(d):
    find(d, "R5")["value"] = "22k"
    find(d, "R4")["nets"][0] = "INT"


@case("missing-sheet", with_sub_sheet)
def _(d):
    d["sheets"][0]["write"] = False


def two_channels():
    root = base()
    key = "/" + uid("root") + "/"
    left, right = key + uid("sheet left"), key + uid("sheet right")
    refs = lambda a, b: {left: a, right: b}
    channel = [
        part("R10", "R", "1k", ["3V3", "~OUT"], sheet_refs=refs("R10", "R20")),
        part("C10", "C", "1n", ["~OUT", "GND"], sheet_refs=refs("C10", "C20")),
    ]
    root["sheets"] += [sheet("left", "channel.kicad_sch", channel),
                       sheet("right", "channel.kicad_sch", channel)]
    return root


@case("repeated-sheet", two_channels)
def _(d):
    for child in d["sheets"]:
        child["parts"][1]["value"] = "2n2"


@case("duplicate-designator")
def _(d):
    find(d, "R3")["ref"] = "R2"


def with_twin():
    root = base()
    root["parts"].append(part("J1", "TWIN", "PAD", ["3V3", "INT"]))
    return root


@case("duplicate-pin", with_twin)
def _(d):
    find(d, "J1")["nets"][1] = "SCK_MCU"


@case("not-on-board")
def _(d):
    find(d, "R3")["on_board"] = False


@case("not-fitted")
def _(d):
    find(d, "R3")["dnp"] = True


@case("symbol-swapped")
def _(d):
    find(d, "U1")["symbol"] = "IMU_B"


@case("moved-only")
def _(d):
    find(d, "R3")["at"] = (200.66, 127.0)


def with_open_pin():
    root = base()
    find(root, "U1")["nets"][3] = None
    find(root, "R1")["nets"][1] = "PULLUP"
    return root


@case("pin-connected", with_open_pin)
def _(d):
    find(d, "U1")["nets"][3] = "PULLUP"


def with_two_units():
    root = base()
    root["parts"].append(part("U5", "DUAL", "LM393", ["OUTA", "INT"]))
    root["sheets"].append(sheet("other half", "sub dir/h\u00e4lfte.kicad_sch", [
        part("U5", "DUAL", "LM393", ["OUTB", "INT"], unit=2),
        part("H1", "HOLE", "M3", []),
    ]))
    return root


@case("units-on-two-sheets", with_two_units)
def _(d):
    # Pin 4 is on the second unit, in a file whose path has a space and an accent.
    d["sheets"][0]["parts"][0]["nets"][1] = "SCK"


def with_equal_units():
    root = with_two_units()
    same = dict(footprint="lib:SO8", fields={"MPN": "A1"})
    find(root, "U5").update(same)
    root["sheets"][0]["parts"][0].update(copy.deepcopy(same))
    return root


@case("unit-fields", with_equal_units)
def _(d):
    # Only the second unit changes. KiCad's netlist gives the first one's fields.
    d["sheets"][0]["parts"][0].update(value="LM2903", footprint="lib:DIP8", fields={"MPN": "B2"},
                                      dnp=True, on_board=False)


@case("no-simulation")
def _(d):
    find(d, "R1")["sim"] = False


def with_private_field():
    root = base()
    find(root, "R1")["private"] = {"Note": "checked"}
    return root


@case("private-field", with_private_field)
def _(d):
    find(d, "R1")["private"]["Note"] = "not checked"


def with_hidden_part():
    root = base()
    root["parts"].append(part("#X1", "R", "1M", ["INT", "GND"]))
    return root


@case("number-sign", with_hidden_part)
def _(d):
    # KiCad leaves out a part with this number, whatever symbol it is.
    find(d, "#X1")["value"] = "2M"


def with_made_up_looking_label():
    root = base()
    for p in root["parts"]:
        p["nets"] = ["Net-(A)" if n == "SCK_MCU" else n for n in p["nets"]]
    return root


@case("label-like-made-up", with_made_up_looking_label)
def _(d):
    for p in d["parts"]:
        p["nets"] = ["Net-(B)" if n == "Net-(A)" else n for n in p["nets"]]


def with_file_path():
    root = base()
    find(root, "R1")["fields"] = {"Source": "${FILEPATH}"}
    return root


@case("file-path", with_file_path)
def _(d):
    # Nothing changes. KiCad fills in the path of the copy it reads.
    pass


@case("pin-type")
def _(d):
    d["pin_types"][("IMU", "3")] = "input"


@case("space-at-end")
def _(d):
    # KiCad 10 drops the space in its netlist.
    find(d, "R2")["value"] = "33R "


def with_variants():
    root = base()
    find(root, "R1")["variants"] = {"Lite": {"dnp": True}, "Pro": {"Value": "4k7"}}
    find(root, "R3")["variants"] = {"Lite": {"Value": "2k2"}}
    return root


V10 = dict(version=("20260306", "10.0"), variants=["Lite", "Pro"])


@case("variant", with_variants, **V10)
def _(d):
    # The base design is the same. In Lite, R3 has another value. In Pro, C1 is
    # no longer fitted and R2 is off the board.
    find(d, "R3")["variants"]["Lite"] = {"Value": "3k3"}
    find(d, "C1")["variants"]["Pro"] = {"dnp": True}
    find(d, "R2")["variants"]["Pro"] = {"on_board": False}


def with_unit_variants():
    root = base()
    lite = {"Lite": {"Value": "LM1"}}
    root["parts"] += [part("U5", "DUAL", "LM393", ["OUTA", "INT"], variants=lite),
                      part("U5", "DUAL", "LM393", ["OUTB", "INT"], unit=2, variants=copy.deepcopy(lite))]
    return root


@case("unit-variant", with_unit_variants, version=V10["version"], variants=["Lite", "Solo"])
def _(d):
    # Only the second unit changes: another value in Lite, and not fitted in Solo.
    second = d["parts"][-1]
    second["variants"] = {"Lite": {"Value": "LM2"}, "Solo": {"dnp": True}}


@case("unit-in-rule-area", with_two_units, version=V10["version"])
def _(d):
    # An area on the second sheet leaves out the second unit of U5.
    d["sheets"][0]["areas"].append((40.64, 40.64, 60.96, 60.96))


def with_text_variables():
    # KiCad's netlist leaves out private fields, so etchy fills these in.
    root = base()
    find(root, "R1")["private"] = {"Note": "${RV}"}
    root["variables"] = {"RV": "a"}
    return root


@case("text-variable", with_text_variables)
def _(d):
    d["variables"]["RV"] = "b"


def with_text_variable_in_text_variable():
    root = with_text_variables()
    find(root, "R1")["private"] = {"Note": "${Whole}"}
    root["variables"] = {"RV": "a", "Whole": "x/${RV}"}
    return root


@case("text-variable-in-another", with_text_variable_in_text_variable)
def _(d):
    d["variables"]["RV"] = "b"


def with_text_variable_on_one_unit():
    root = with_two_units()
    find(root, "U5")["value"] = "LM1"
    root["sheets"][0]["parts"][0]["value"] = "${RV}"
    root["variables"] = {"RV": "LM1"}
    return root


@case("text-variable-unit", with_text_variable_on_one_unit)
def _(d):
    # The units had the same value, written in two ways.
    d["variables"]["RV"] = "LM2"


def with_text_variable_in_a_variant():
    root = with_two_units()
    root["sheets"][0]["parts"][0]["variants"] = {"Lite": {"MPN": "${RV}"}}
    root["variables"] = {"RV": "a"}
    return root


@case("text-variable-variant", with_text_variable_in_a_variant, version=V10["version"], variants=["Lite"])
def _(d):
    d["variables"]["RV"] = "b"


def with_one_unit():
    root = base()
    root["parts"].append(part("U5", "DUAL", "LM393", ["OUTA", "INT"]))
    return root


@case("unit-added", with_one_unit)
def _(d):
    # Its pins are not connected to anything.
    d["parts"].append(part("U5", "DUAL", "LM393", [False, False], unit=2))


def with_repeated_field():
    root = base()
    find(root, "R1").update(fields={"MPN": "1"}, again={"MPN": "2"})
    return root


@case("repeated-field", with_repeated_field)
def _(d):
    # KiCad 9 reads the last of the two and says nothing of the first.
    find(d, "R1")["fields"]["MPN"] = "3"


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE
    for name, (old, new, options) in CASES.items():
        write_design(out / name / "old", old, **options)
        write_design(out / name / "new", new, **options)


if __name__ == "__main__":
    main()
