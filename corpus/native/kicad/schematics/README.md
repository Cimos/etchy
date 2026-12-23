# KiCad schematic cases

Each folder is a small schematic made for etchy, before (`old`) and after (`new`)
one edit. `make_fixtures.py` writes the schematics; the edits are described there.

`expected.txt` is what etchy should say, without its "Read with" line. It is
written by hand from the edit and never copied from etchy's output. If it starts
with `ERROR`, the comparison has to fail with a message containing each of the
lines below.

Four cases are in KiCad 10's format, because they need design variants or its rule
areas. The rest are in KiCad 9's.

A second test uses the same schematics: it changes every field and setting of every
symbol and every text variable, one at a time, and each change has to be listed.

Run them against a real KiCad 9 or 10:

```sh
ETCHY_TEST_KICAD=1 cargo test -p etchy-convert --test real_kicad
```

`netlists/` holds netlists written by KiCad, for tests that need no KiCad.
