"""Part of etchy. Reads an Altium project with the user's altium_monkey and writes
what it says as JSON. All comparing and checking is done by etchy.

    python -I -c <this file> version [folder ...]
    python -I -c <this file> read <project> <output> [folder ...]

The folders are those of the designs. Nothing is imported from them.
"""

import json
import os
import sys

NO_MODULE = 3


def inside(path, folders):
    path = os.path.realpath(path)
    return any(path == f or path.startswith(f.rstrip(os.sep) + os.sep) for f in folders)


def guard(folder):
    """A design is only text to read. Nothing that it says may start a program, reach
    another computer or write outside the temporary folder."""
    folder = os.path.realpath(folder)

    def check(event, args):
        refused = event.startswith(("subprocess.", "socket.", "os.exec", "os.spawn", "urllib."))
        refused = refused or event in ("os.system", "os.posix_spawn", "os.startfile", "os.fork")
        if event == "open" and isinstance(args[0], (str, bytes)):
            path = os.fsdecode(args[0])
            writes = isinstance(args[1], str) and any(c in args[1] for c in "wax+")
            refused = path.replace("\\", "/").startswith("//")
            refused = refused or writes and path != os.devnull and not inside(path, [folder])
        if refused:
            raise PermissionError(f"etchy does not allow {event} while a design is read: {args}")

    sys.addaudithook(check)


def sheets_of(design, graph):
    """Every sheet as often as the design has it, and where each is in the list."""
    names = {}
    for document in design.compile().physical_documents:
        key = document.source_path, document.physical_instance_unique_id or ""
        names[key] = document.id, document.physical_instance_path
    files = {p["id"]: p["display_name"] for p in graph["page_definitions"]}
    sheets, by_page, by_document = [], {}, {}
    for page in graph["page_occurrences"]:
        path = page["source_identity"]["sch.source_key.source_path"]
        if path.startswith("$root/"):
            path = "".join("\\" + part for part in path.split("/")[2:])
        file = files[page["page_definition_ref"]]
        # In a flat design a sheet is one document however often it is drawn.
        document, name = names.get((file, path)) or names.get((file, ""), ("", file))
        by_page[page["id"]] = by_document[document] = len(sheets)
        sheets.append({"file": file, "path": path, "name": name})
    return sheets, by_page, by_document


def parts_of(payload, by_page):
    units = {}
    for symbol in payload["compiled_schematic_graph"]["component_occurrences"]:
        units.setdefault(symbol["physical_designator"], []).append(
            {
                "sheet": by_page[symbol["page_occurrence_ref"]],
                "id": symbol["source_identity"]["sch.source_key.source_uuid"],
                "unit": symbol["unit"],
            }
        )
    pins = {}
    for net in payload["nets"]:
        for pin in net["endpoints"]:
            if pin["role"] == "pin":
                row = {"number": pin["pin"], "name": pin["pin_name"], "type": pin.get("pin_type", "")}
                pins.setdefault(pin["designator"], []).append(row)
    return [
        {
            "designator": part["designator"],
            "logical": part["logical_designator"],
            "value": part["value"],
            "footprint": part["footprint"],
            "symbol": part["library_ref"],
            "parameters": part["parameters"],
            "units": units.get(part["designator"], []),
            "pins": pins.get(part["designator"], []),
        }
        for part in payload["components"]
    ]


def nets_of(payload, by_document):
    return [
        {
            "name": net["name"],
            "aliases": net["aliases"],
            # What a person wrote: labels, ports, power ports and entries.
            "labels": sorted({s["name"] for s in net["name_sources"] if s["role"] == "candidate" and s["source"] != "pin"}),
            "sheets": sorted({by_document[s] for s in net["source_sheets"] if s in by_document}),
            "pins": [
                {"part": pin["designator"], "number": pin["pin"], "id": pin["object_id"]}
                for pin in net["endpoints"]
                if pin["role"] == "pin"
            ],
        }
        for net in payload["nets"]
    ]


def look_up_first():
    """altium_monkey sorts names with the system's ICU library. Python runs ldconfig to
    find that, so it is done here, before any of the design is read."""
    import ctypes.util
    import functools

    ctypes.util.find_library = functools.lru_cache(maxsize=None)(ctypes.util.find_library)
    for name in ("icui18n", "icuuc", "icucore"):
        ctypes.util.find_library(name)


def read(project, output):
    from altium_monkey import AltiumDesign

    guard(os.path.dirname(project))
    design = AltiumDesign.from_prjpcb(project)
    payload = design.to_json(include_indexes=False, include_compile_metadata=True, include_pnp=False)
    if payload["schema"] != "altium_monkey.design.b0":
        sys.exit("altium_monkey answers in the unknown form " + payload["schema"])
    sheets, by_page, by_document = sheets_of(design, payload["compiled_schematic_graph"])
    said = [(d["severity"], d["code"] + ": " + d["message"]) for d in payload["diagnostics"]]
    result = {
        "format": 1,
        "altium_monkey": version(),
        "annotation": payload["compile"]["annotation"]["status"],
        "sheets": sheets,
        "parts": parts_of(payload, by_page),
        "nets": nets_of(payload, by_document),
        "variants": [
            {
                "name": variant["name"],
                "not_fitted": variant["dnp"],
                "changes": variant.get("variations", []),
                "parameters": variant.get("param_variations", []),
            }
            for variant in payload["variants"]
        ],
        "errors": [text for severity, text in said if severity == "error"],
        "warnings": [text for severity, text in said if severity != "error"],
    }
    with open(output, "w", encoding="utf-8") as file:
        json.dump(result, file)


def version():
    from importlib.metadata import version

    return version("altium-monkey")


def main(command, *args):
    folders = [os.path.realpath(f) for f in args[2 if command == "read" else 0 :]]
    sys.path[:] = [p for p in sys.path if not inside(p, folders)]
    try:
        if command == "version":
            print("altium_monkey", version())
        else:
            look_up_first()
            import altium_monkey  # noqa: F401
    except ImportError as problem:
        print(problem, file=sys.stderr)
        sys.exit(NO_MODULE)
    if command == "read":
        read(*args[:2])


main(*sys.argv[1:])
