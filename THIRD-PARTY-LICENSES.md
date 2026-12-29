# Third-party licenses and bundled assets

etchy is licensed **MIT OR Apache-2.0** (see `LICENSE-MIT` and `LICENSE-APACHE`).
This file records third-party material redistributed in this repository or in
the binaries it produces.

## Rust dependencies

All crate dependencies resolve to permissive licenses (MIT, Apache-2.0,
BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, BSL-1.0, OFL-1.1, Ubuntu-font-1.0).
This is enforced in CI by `cargo deny` against the allow-list in `deny.toml`;
copyleft licenses (GPL/AGPL/LGPL/MPL) are blocked. Run `cargo deny check
licenses` to reproduce.

## Programs etchy runs

To compare schematics, etchy starts the **KiCad** command line program (`kicad-cli`,
GPL-3.0-or-later) that the user has installed. KiCad is not included in etchy, linked
into it or downloaded by it. etchy's tests run it in KiCad's official container images.

## Bundled fonts

- **JetBrains Mono** (400/500/700) and **Zilla Slab** (700) — shipped as
  `.woff2` under `site/assets/fonts/`, each with its SIL Open Font License 1.1
  text (`OFL-JetBrainsMono.txt`, `OFL-ZillaSlab.txt`). Names unmodified.
- The native/wasm GUI embeds **eframe/egui**'s default fonts (Ubuntu-Light,
  Hack, Noto Emoji, emoji-icon-font), covered by OFL-1.1 / Ubuntu-font-1.0 via
  the upstream crate.

- **Newstroke**, the line font of KiCad, by Vladimir Uryvaev and others — `crates/etchy-kicad/font/newstroke.txt`,
  released under CC0. Taken from KiCad's glyph libraries and not from its GPL source file; see the `README.md` beside it.

## Bundled sample data

- **Demo board** — `crates/etchy-gui/assets/demo/{old,new}/`: the author's own
  Mad_RP2040 fab pack (<https://github.com/Cimos/Mad_RP2040>), used with
  permission. See that directory's `README.md`.
- **Schematic cases** — `corpus/native/kicad/schematics/`: made for etchy. The
  netlists in it were written by KiCad from those schematics.
- **Synthetic corpus** — `corpus/synthetic/`: generated test fixtures, etchy's
  own (see `corpus/tools/`).
- **Schematic PDF fixtures** — `corpus/pdf/{old,new}.pdf`: see
  `corpus/pdf/README.md` for provenance and licence (GPL-2+, test fixtures only).
- **Native KiCad 7 fixtures and oracle exports** —
  `corpus/native/kicad/{fixtures,oracles}/`: reduced from the
  `test_pads_inside_pads` board in Ubuntu's `kicad-demos
  7.0.11+dfsg-1build4`, then loaded and exported by KiCad 7.0.11. Ubuntu's
  package copyright assigns `demos/*` GPL-2+. These are test fixtures only; see
  `corpus/native/kicad/README.md` and `manifest.toml` for hashes and provenance.
- **Native KiCad board files** — `corpus/native/kicad/mad_rp2040/{old,new}/`:
  the author's own Mad_RP2040 board at tags v0.0.0 and v0.0.1, MIT licensed
  (<https://github.com/Cimos/Mad_RP2040>); the sources of the demo packs above.

## Brand

`assets/brand/` and `site/assets/brand/` are etchy's own identity — no
third-party licence applies.
