"""Part of etchy. Reads an Altium project with the user's altium_monkey and writes
what it says as JSON. All comparing and checking is done by etchy.

    python -I -S -X utf8 -c <this file> version [folder ...]
    python -I -S -X utf8 -c <this file> read <project> <output> [folder ...]
    python -I -S -X utf8 -c <this file> boards <folder> <output> [folder ...]
    python -I -S -X utf8 -c <this file> draw <folder> <output> [folder ...]

The folders are those of both designs. Nothing is loaded from them. With -S Python does
not look at its packages by itself, since a .pth file among them can lead anywhere and
even run code. This script adds the packages, and refuses a way into a design.
"""

import json
import os
import re
import site
import stat
import sys

NO_MODULE = 3

# Letters of one drawing, and of all together. etchy itself stops at a little more.
MOST_IN_ONE = 64 * 1024 * 1024
MOST_DRAWN = 500 * 1024 * 1024


def is_remote(path):
    # `\\\\?\\C:\\x` is the long form of a path on this computer.
    if re.match(r"[\\/]{2}\?[\\/][A-Za-z]:", path):
        return False
    return path.replace("\\", "/").startswith(("//", "/??/"))


def link_at(path):
    """Where a link leads, or None. Python does not take a junction of Windows for a link."""
    found = os.lstat(path) if os.path.lexists(path) else None
    is_junction = getattr(found, "st_reparse_tag", 0) == getattr(stat, "IO_REPARSE_TAG_MOUNT_POINT", None)
    if not found or not (stat.S_ISLNK(found.st_mode) or is_junction):
        return None
    target = os.readlink(path)
    # Windows writes a whole path in its long form. A disk that has no letter is no other place.
    if re.match(r"\\\\\?\\[A-Za-z]:", target):
        return target[4:]
    return None if target.startswith("\\\\?\\Volume{") else target


def places(path):
    """Every place that the system passes on the way to a path, from the top: the folders as
    they are named, and those that links lead to."""
    path = os.path.join(os.getcwd(), path)
    links = 0
    while True:
        if is_remote(path):
            raise PermissionError(f"etchy does not follow {path} to another computer")
        drive, rest = os.path.splitdrive(path)
        at, parts = drive + os.sep, re.split(r"[\\/]" if os.name == "nt" else "/", rest)
        yield at
        # A drive letter can stand for a folder. Then it goes on from that folder, since a link
        # can also lead out of it to the folders above.
        real = os.path.realpath(at)
        if os.path.dirname(real) != real:
            links += 1
            if links > 40:
                raise PermissionError(f"etchy does not follow {path}, which leads to itself")
            path = os.path.join(real, *parts)
            continue
        for n, part in enumerate(parts):
            if part in ("", "."):
                continue
            if part == "..":
                at = os.path.dirname(at)
                continue
            at = os.path.join(at, part)
            yield at
            target = link_at(at)
            if target is not None:
                links += 1
                if links > 40:
                    raise PermissionError(f"etchy does not follow {path}, which leads to itself")
                path = os.path.join(os.path.dirname(at), target, *parts[n + 1 :])
                break
        else:
            return


def identity(path):
    """What a file or folder is, whatever it is called, as os.path.samefile compares. None
    only if nothing is there. Any other problem is raised, and so refuses what was asked."""
    try:
        found = os.stat(path)
    except (FileNotFoundError, NotADirectoryError, ValueError):
        return None
    return (found.st_dev, found.st_ino) if found.st_ino else os.path.normcase(os.path.realpath(path))


def above(path):
    while True:
        yield path
        path, last = os.path.dirname(path), path
        if path == last:
            return


def inside(path, folders):
    """Whether a path is in one of these folders, given by their identity: where it is
    named, where it really is, or at any link between. Whoever can change a link decides
    where it leads. Every folder above a place is a place on the way as well. At the end
    all is looked at once more as the system resolves it."""
    if not folders:
        return False
    if any(identity(place) in folders for place in places(path)):
        return True
    return any(identity(place) in folders for place in above(os.path.realpath(path)))


def refuse(path, what):
    sys.exit(f"etchy refuses this Python: {what} {path} is in the folder of a design")


def keep_out(folders, own):
    """Refuses to open, load or start anything in the folder of a design, however it got
    there. `own` is etchy's temporary folder, which can be below one. A program has to be
    given by its whole path, so that none is looked for. After the imports `guard` refuses
    every program."""

    def may_start(event, args):
        if event in ("os.system", "os.startfile", "os.spawn"):
            return False
        path, line = args[0], args[1]
        if not isinstance(path, (str, bytes, os.PathLike)):
            return False
        path = os.fsdecode(os.fspath(path))
        # What a shell is told to run could be looked for.
        shell = isinstance(line, (list, tuple)) and list(line[1:2]) in (["-c"], ["/c"], [b"-c"])
        return os.path.isabs(path) and not is_remote(path) and not inside(path, folders) and not shell

    starts = ("subprocess.Popen", "os.exec", "os.posix_spawn", "os.spawn", "os.startfile", "os.system", "_winapi.CreateProcess")

    def check(event, args):
        if event in starts:
            if not may_start(event, args):
                raise PermissionError(f"etchy does not let a package start {args[0] or args[1]}")
            return
        if event == "import":
            path = args[1]
        elif event in ("open", "ctypes.dlopen"):
            path = args[0]
        else:
            return
        if not isinstance(path, (str, bytes, os.PathLike)):
            return
        path = os.fsdecode(os.fspath(path))
        if inside(path, folders) and not inside(os.path.realpath(path), own):
            raise PermissionError(f"etchy does not load {path}, which is in the folder of a design")

    sys.addaudithook(check)


def add_packages(folders):
    """What Python's own `site` does, without running any code from a .pth file."""
    root = os.path.dirname(os.path.dirname(os.path.abspath(sys.executable)))
    roots, found = [sys.prefix, sys.exec_prefix], []
    settings = os.path.join(root, "pyvenv.cfg")
    if os.path.isfile(settings):
        with open(settings, encoding="utf-8") as file:
            shared = re.search(r"(?im)^include-system-site-packages\s*=\s*true\s*$", file.read())
        roots = [sys.base_prefix, sys.base_exec_prefix] if shared else []
        # Linux distributions change what `site` says, but not where an environment has them.
        version = "python%d.%d" % sys.version_info[:2]
        lib = [["Lib"]] if os.name == "nt" else [["lib", version], ["lib64", version]]
        found = [os.path.join(root, *folder, "site-packages") for folder in lib]
    found += site.getsitepackages(roots) if roots else []
    for path in [sys.executable, root, sys.prefix, sys.base_prefix, *sys.path]:
        if path and inside(path, folders):
            refuse(path, "its folder")
    for packages in dict.fromkeys(found):
        if not os.path.isdir(packages):
            continue
        if inside(packages, folders):
            refuse(packages, "its folder")
        sys.path.append(packages)
        for name in sorted(os.listdir(packages)):
            if not name.endswith(".pth"):
                continue
            with open(os.path.join(packages, name), encoding="utf-8", errors="replace") as file:
                lines = file.read().splitlines()
            for line in lines:
                path = os.path.join(packages, line.strip())
                if not line.strip() or line.startswith(("#", "import ", "import\t")):
                    continue
                if inside(path, folders):
                    refuse(path, f"{name} leads to")
                if os.path.isdir(path) and path not in sys.path:
                    sys.path.append(path)


def check_modules(folders):
    for module in list(sys.modules.values()):
        path = getattr(module, "__file__", None)
        if isinstance(path, str) and inside(path, folders):
            refuse(path, "the module")


def guard(folder):
    """Nothing is written, started or connected to while a design is read. This is only
    the second line of defence. The first is that the folder holds nothing but files that
    etchy wrote, which name no other file. Python does not report everything here: not
    os.stat, for one, and not what a compiled module does by itself."""
    folder = {identity(folder)}
    starts = ("os.exec", "os.fork", "os.kill", "os.posix_spawn", "os.spawn", "os.startfile", "os.system")
    families = ("_winapi", "ftplib", "http", "imaplib", "poplib", "pty", "smtplib", "socket", "subprocess", "urllib", "webbrowser")
    changes = ("os", "shutil", "sqlite3", "tempfile")
    only_read = ("os.add_dll_directory", "os.fwalk", "os.listdir", "os.scandir", "os.walk")
    write_flags = os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC | os.O_APPEND
    # altium_monkey sorts names with the system's own ICU library.
    icu = re.compile(r"(lib)?icu[a-z0-9]*(\.[a-z0-9]+)*", re.IGNORECASE)

    def text(path):
        return os.fsdecode(os.fspath(path))

    def paths_in(args):
        # Only for events that are about files. Others can have any bytes, such as the code
        # of a module that is imported late, and Windows takes only UTF-8 for a path.
        # A number stands for a file that is open already.
        return [text(a) for a in args if isinstance(a, (str, bytes, os.PathLike))]

    def allowed(event, args):
        family = event.partition(".")[0]
        if event == "open":
            if isinstance(args[0], int):
                return True
            path, mode, flags = text(args[0]), args[1], args[2]
            writes = isinstance(mode, str) and any(c in mode for c in "wax+")
            writes = writes or isinstance(flags, int) and flags & write_flags
            return not writes and not is_remote(path)
        if event == "ctypes.dlopen":
            paths = paths_in(args)
            name = os.path.basename(paths[0]) if paths else ""
            local = bool(paths) and not is_remote(paths[0]) and not inside(paths[0], folder)
            return local and bool(icu.fullmatch(name))
        if event.startswith(starts) or family in families:
            return False
        if event in only_read:
            return not any(map(is_remote, paths_in(args)))
        return family not in changes or event in ("os.putenv", "os.unsetenv")

    def check(event, args):
        if not allowed(event, args):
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
    """altium_monkey sorts names with the system's ICU library. Python runs other programs
    to find that, so it is done here, before anything of the design is read."""
    import ctypes.util

    names = ["icucore"] if sys.platform == "darwin" else ["icui18n", "icuuc"]
    known = {name: ctypes.util.find_library(name) for name in names}
    ctypes.util.find_library = known.get


def read(project, output, folders):
    from altium_monkey import AltiumDesign

    # After this nothing can be opened for writing.
    output = open(output, "w", encoding="utf-8")
    guard(os.path.dirname(project))
    design = AltiumDesign.from_prjpcb(project)
    payload = design.to_json(include_indexes=False, include_compile_metadata=True, include_pnp=False)
    if payload["schema"] != "altium_monkey.design.b0":
        sys.exit("altium_monkey answers in the unknown form " + payload["schema"])
    sheets, by_page, by_document = sheets_of(design, payload["compiled_schematic_graph"])
    said = [
        (d["severity"], d["code"] + ": " + d["message"], d.get("source_id") or "")
        for d in payload["diagnostics"]
    ]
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
        "errors": [
            {"text": text, "id": source} for severity, text, source in said if severity == "error"
        ],
        "warnings": [text for severity, text, _ in said if severity != "error"],
    }
    check_modules(folders)
    with output:
        json.dump(result, output)


def boards(folder, output):
    """The parts, pads and nets that boards store, one after another."""
    from altium_monkey import AltiumPcbDoc

    files = sorted(os.listdir(folder))
    output = open(output, "w", encoding="utf-8")
    guard(folder)
    answers = []
    for name in files:
        try:
            answers.append(board(AltiumPcbDoc.from_file(os.path.join(folder, name))))
        except Exception as problem:
            answers.append({"problem": f"{type(problem).__name__}: {problem}"[:500]})
    with output:
        json.dump({"boards": answers}, output)


def board(read):
    shown = {}
    for text in read.texts:
        if text.is_designator:
            shown.setdefault(text.component_index, []).append(text.text_content)
    return {
        "parts": [{"stored": c.designator, "shown": shown.get(n, [])} for n, c in enumerate(read.components)],
        "nets": [net.name for net in read.nets],
        "pads": [[pad.component_index, pad.designator, pad.net_index] for pad in read.pads],
    }


def draw(folder, output):
    """Each sheet as SVG in a line of its own, written as soon as it is drawn. Text becomes
    lines, so no font is needed to show it."""
    from altium_monkey import AltiumSchDoc
    from altium_monkey.sch_paint_ir import SchPaintSvgOptions

    files = sorted(os.listdir(folder))
    output = open(output, "w", encoding="utf-8")
    options = SchPaintSvgOptions(text_mode="paths")
    guard(folder)
    left = MOST_DRAWN
    for name in files:
        try:
            sheet = AltiumSchDoc(os.path.join(folder, name))
            svg = sheet.to_svg(include_border=False, options=options)
            line = json.dumps({"svg": svg}) if len(svg) <= min(left, MOST_IN_ONE) else ""
            if not line or len(line) > left:
                line = json.dumps({"problem": "the drawing is larger than etchy shows"})
        except Exception as problem:
            line = json.dumps({"problem": f"{type(problem).__name__}: {problem}"[:500]})
        left -= len(line)
        output.write(line + "\n")
        output.flush()
    output.close()


def version():
    from importlib.metadata import version

    return version("altium-monkey")


def main(command, *args):
    reads = command in ("read", "boards", "draw")
    folders = args[2 if reads else 0 :]
    try:
        folders = {identity(f) for f in folders} - {None}
    except OSError as problem:
        sys.exit(f"etchy can't tell what is in the folder of a design: {problem}")
    own = {identity(os.path.dirname(args[1]))} if reads else set()
    add_packages(folders)
    keep_out(folders, own)
    try:
        if command == "version":
            print("altium_monkey", version())
        else:
            look_up_first()
            import altium_monkey  # noqa: F401
    except ImportError as problem:
        print(problem, file=sys.stderr)
        sys.exit(NO_MODULE)
    if reads:
        check_modules(folders)
    if command == "read":
        read(*args[:2], folders)
    elif command != "version":
        (boards if command == "boards" else draw)(*args[:2])
        check_modules(folders)


main(*sys.argv[1:])
