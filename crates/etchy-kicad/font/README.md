# KiCad's line font

`newstroke.txt` has the shapes of 2,526 characters of Newstroke, the font that KiCad draws text with, by Vladimir
Uryvaev and others. It is written by `make_font.py` from the glyph libraries in
[`tools/newstroke`](https://github.com/KiCad/kicad-source-mirror/tree/aaa4194c9911046c1205e165c645f37f51b129a9/tools/newstroke)
of KiCad, whose `README.txt` says "Released under CC0 licence". Nothing comes from KiCad's `newstroke_font.cpp`, which
has a GPL notice. The script checks the hashes of the files that it reads.

Chinese, Japanese and Korean characters are not included. Four more are left out, `ȸ ȹ ᾘ ⊘`, because KiCad 7 and 9
draw them in different ways. etchy says so if a text has a character that is not here.

`crates/etchy-kicad/tests/draw.rs` compares every character with what KiCad 7 and 9 plot.
