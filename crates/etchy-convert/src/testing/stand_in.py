"""A stand-in for altium_monkey, written for etchy's tests. It has the few calls that
etchy's script uses. Nets are found in the simplest way: pins at one point, a label at
such a point, and pins with the same label. TWEAK is replaced by each test."""

import re
import sys
import types


class Row:
    def __init__(self, **values):
        self.__dict__.update(values)


def records(path):
    data = open(path, "rb").read()
    out = []
    for text in re.findall(rb"\|(?:RECORD|HEADER)=[^\0]*\0", data):
        pieces = [p.split("=", 1) for p in text[:-1].decode("cp1252").split("|") if "=" in p]
        out.append({k.upper(): v for k, v in pieces})
    return [r for r in out if "HEADER" not in r]


class AltiumDesign:
    @classmethod
    def from_prjpcb(cls, path):
        design = cls()
        design.path = path.replace("\\", "/").rsplit("/", 1)[1]
        design.folder = path.replace("\\", "/").rsplit("/", 1)[0] + "/"
        design.text = open(path, encoding="utf-8-sig").read()
        design.files = re.findall(r"DocumentPath=(.*)", design.text)
        design.before()
        return design

    def before(self):
        pass

    def compile(self):
        return Row(physical_documents=[])

    def pages(self, sheets, file, path):
        yield file, path
        for n, r in enumerate(sheets[file]):
            if r["RECORD"] == "15":
                own = {q["RECORD"]: q for q in sheets[file] if q.get("OWNERINDEX") == str(n)}
                times = re.match(r"Repeat\(.*,(\d+),(\d+)\)", own["32"]["TEXT"])
                numbers = range(1, int(times[2]) - int(times[1]) + 2) if times else [""]
                for number in numbers:
                    below = f"{path}\\{number}{r['UNIQUEID']}"
                    yield from self.pages(sheets, own["33"]["TEXT"], below)

    def to_json(self, **options):
        sheets = {f: records(self.folder + f) for f in self.files}
        below = {r["TEXT"] for s in sheets.values() for r in s if r["RECORD"] == "33"}
        pages = [p for f in self.files if f not in below for p in self.pages(sheets, f, "")]
        occurrences, components, points, labels = [], {}, {}, {}
        for number, (file, path) in enumerate(pages):
            rows = sheets[file]
            for r in rows:
                if r["RECORD"] == "25":
                    at = number, r.get("LOCATION.X", "0"), r.get("LOCATION.Y", "0")
                    labels[at] = r["TEXT"]
            for n, r in enumerate(rows):
                if r["RECORD"] != "1":
                    continue
                own = [q for q in rows if q.get("OWNERINDEX") == str(n)]
                name = next(q["TEXT"] for q in own if q["RECORD"] == "34")
                physical = name + path.replace("\\", "_") if path else name
                texts = {q["NAME"]: q.get("TEXT", "") for q in own if q["RECORD"] == "41"}
                lists = [str(k) for k, q in enumerate(rows) if q["RECORD"] == "44" and q in own]
                models = [q["MODELNAME"] for q in rows if q["RECORD"] == "45" and q["OWNERINDEX"] in lists]
                occurrences.append(
                    {
                        "page_occurrence_ref": number,
                        "physical_designator": physical,
                        "source_identity": {"sch.source_key.source_uuid": r["UNIQUEID"]},
                        "unit": int(r["CURRENTPARTID"]),
                    }
                )
                components[physical] = {
                    "designator": physical,
                    "logical_designator": name,
                    "value": texts.get("Comment", ""),
                    "footprint": models[0] if models else "",
                    "library_ref": r["LIBREFERENCE"],
                    "parameters": texts,
                }
                for q in own:
                    if q["RECORD"] != "2" or q["OWNERPARTID"] != r["CURRENTPARTID"]:
                        continue
                    bits, length = int(q["PINCONGLOMERATE"]), int(q["PINLENGTH"])
                    x = int(q.get("LOCATION.X", 0)) + (length if bits & 3 == 0 else -length)
                    pin = {
                        "role": "pin",
                        "designator": physical,
                        "pin": q["DESIGNATOR"],
                        "pin_name": q["NAME"],
                        "object_id": q["UNIQUEID"],
                    }
                    points.setdefault((number, str(x), q.get("LOCATION.Y", "0")), []).append(pin)
        nets = {}
        for at, pins in points.items():
            label = labels.get(at)
            name = label or f"Net{pins[0]['designator']}_{pins[0]['pin']}"
            nets.setdefault(name, (label, []))[1].extend(pins)
        variants = []
        for text in self.text.split("[ProjectVariant")[1:]:
            text = text.split("\n[")[0]
            rows = [dict(p.split("=", 1) for p in row.split("|")) for row in re.findall(r"\nVariation\d+=(.*)", text)]
            name = re.search(r"\nDescription=(.*)", text)[1]
            variants.append({"name": name, "dnp": [r["Designator"] for r in rows if r["Kind"] == "1"]})
        payload = {
            "schema": "altium_monkey.design.b0",
            "compile": {"annotation": {"status": "absent"}},
            "diagnostics": [],
            "components": list(components.values()),
            "variants": variants,
            "nets": [
                {
                    "name": name,
                    "aliases": [],
                    "name_sources": [{"name": label, "role": "candidate", "source": "net_label"}] if label else [],
                    "source_sheets": [],
                    "endpoints": pins,
                }
                for name, (label, pins) in nets.items()
            ],
            "compiled_schematic_graph": {
                "page_definitions": [{"id": f, "display_name": f} for f in self.files],
                "page_occurrences": [
                    {
                        "id": n,
                        "page_definition_ref": file,
                        "source_identity": {"sch.source_key.source_path": path or "$root/" + file},
                    }
                    for n, (file, path) in enumerate(pages)
                ],
                "component_occurrences": occurrences,
            },
        }
        self.tweak(payload)
        return payload

    def tweak(self, payload):
        pass


class AltiumPcbDoc:
    @classmethod
    def from_file(cls, path):
        data = open(path, "rb").read()
        board = cls()
        named = lambda key: re.findall(rb"\|" + key + rb"=([^|\0]*)", data)
        board.components = [Row(designator=n.decode("cp1252")) for n in named(b"SOURCEDESIGNATOR")]
        board.nets = [Row(name=n.decode("cp1252")) for n in named(b"NAME")]
        number = lambda text: int(text) if text else None
        pads = [p.decode().split(",") for p in re.findall(rb"<pad ([^>]*)>", data)]
        board.pads = [Row(component_index=number(c), designator=d, net_index=number(n)) for c, d, n in pads]
        board.texts = []
        return board


class AltiumSchDoc:
    """Draws no lines, only every text of the sheet, in its order."""

    def __init__(self, path):
        self.records = records(path)

    def to_svg(self, include_border, options):
        assert options.text_mode == "paths" and not include_border
        size = self.size()
        texts = [r["TEXT"] for r in self.records if "TEXT" in r]
        return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size}"><desc>{texts}</desc></svg>'

    def size(self):
        return "15000 9500"


# `altium_monkey.sch_paint_ir`, of which only this is used.
_paint = types.ModuleType("altium_monkey.sch_paint_ir")
_paint.SchPaintSvgOptions = Row
sys.modules[_paint.__name__] = _paint


# TWEAK
