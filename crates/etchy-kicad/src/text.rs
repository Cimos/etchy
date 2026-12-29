//! KiCad's own font, and where each line of a text goes.
//!
//! The shapes are Newstroke, which is under CC0; see `font/README.md`. The distances were measured
//! in what KiCad 7 and 9 plot.

use std::collections::HashMap;
use std::sync::OnceLock;

type P = (f64, f64);

/// How a text is written. All lengths are in nm.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Style {
    pub height: f64,
    pub width: f64,
    pub pen: f64,
    /// The width of the line that says where the text starts.
    pub placed_by: f64,
    pub is_italic: bool,
    /// -1 is held at the left, 0 in the middle and 1 at the right.
    pub across: i8,
    /// -1 is held at the top, 0 in the middle and 1 at the bottom.
    pub down: i8,
    /// The KiCad that saved the board.
    pub producer: u8,
}

/// One character: where it starts and ends, and its lines, in 1/21 of the height.
struct Glyph {
    from: f64,
    to: f64,
    lines: Vec<Vec<P>>,
}

const UNITS: f64 = 21.0;

fn glyph(code: char) -> Option<&'static Glyph> {
    static FONT: OnceLock<HashMap<char, Glyph>> = OnceLock::new();
    let font = FONT.get_or_init(|| {
        let number = |b: u8| f64::from(b) - f64::from(b'R');
        let read = |line: &str| -> Option<(char, Glyph)> {
            let mut parts = line.split(' ');
            let code = char::from_u32(u32::from_str_radix(parts.next()?, 16).ok()?)?;
            let ends = parts.next()?.as_bytes();
            let line = |part: &str| -> Vec<P> {
                let (pairs, _) = part.as_bytes().as_chunks::<2>();
                pairs
                    .iter()
                    .map(|[x, y]| (number(*x), number(*y)))
                    .collect()
            };
            let glyph = Glyph {
                from: number(ends[0]),
                to: number(ends[1]),
                lines: parts.map(line).collect(),
            };
            Some((code, glyph))
        };
        include_str!("../font/newstroke.txt")
            .lines()
            .filter_map(read)
            .collect()
    });
    font.get(&code)
}

/// A part of a line that is written the same way.
#[derive(Clone, Copy, PartialEq)]
enum Raise {
    No,
    Up,
    Down,
}

/// A character, or the start or end of a bar over some of them.
enum Item {
    Char(char, Raise),
    BarFrom,
    BarTo,
    Tab,
    /// A mark starts or ends.
    NewPart,
}

/// Takes `~{bar}`, `^{up}` and `_{down}` apart, also one in another. One that never ends is not a
/// mark, but the characters that it is written with.
fn items(line: &str) -> Vec<Item> {
    let chars: Vec<char> = line.chars().collect();
    let is_mark = |n: usize| {
        matches!(chars[n], '~' | '^' | '_') && chars.get(n + 1).is_some_and(|c| *c == '{')
    };
    // The marks that end. Other brackets go in pairs too.
    let mut ends = vec![false; chars.len()];
    let mut open: Vec<Option<usize>> = Vec::new();
    for (n, c) in chars.iter().enumerate() {
        match c {
            '{' => open.push(n.checked_sub(1).filter(|n| is_mark(*n))),
            '}' => {
                if let Some(Some(mark)) = open.pop() {
                    ends[mark] = true;
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut open: Vec<Option<(char, Raise)>> = Vec::new();
    let mut raise = Raise::No;
    let mut n = 0;
    while let Some(c) = chars.get(n).copied() {
        n += 1;
        match c {
            '~' | '^' | '_' if ends[n - 1] => {
                n += 1;
                open.push(Some((c, raise)));
                match c {
                    '~' => out.push(Item::BarFrom),
                    '^' => raise = Raise::Up,
                    _ => raise = Raise::Down,
                }
                out.push(Item::NewPart);
            }
            '{' => {
                open.push(None);
                out.push(Item::Char(c, raise));
            }
            '}' => match open.pop() {
                Some(Some((kind, before))) => {
                    raise = before;
                    if kind == '~' {
                        // Nothing under it, no bar.
                        if matches!(out[..], [.., Item::BarFrom, Item::NewPart]) {
                            out.truncate(out.len() - 2);
                        } else {
                            out.push(Item::BarTo);
                        }
                    }
                    out.push(Item::NewPart);
                }
                _ => out.push(Item::Char(c, raise)),
            },
            '\t' => out.push(Item::Tab),
            _ => out.push(Item::Char(c, raise)),
        }
    }
    out
}

/// Whether KiCad 6 draws a text in another way than later ones: marks that never end, have nothing in
/// them, or have brackets, a tab or another raised part in them, marks in a text that leans or beside a
/// tab, and tabs that change where a text starts.
pub(crate) fn is_odd_in_kicad_6(text: &str, style: &Style) -> bool {
    let has_mark = ["~{", "^{", "_{"].iter().any(|m| text.contains(m));
    let has_tab = text.contains('\t');
    if has_mark && (has_tab || style.is_italic) {
        return true;
    }
    let marked = |line: &str| {
        let chars: Vec<char> = line.chars().collect();
        let mut open: Vec<char> = Vec::new();
        for (n, c) in chars.iter().enumerate() {
            let before = n.checked_sub(1).map_or(' ', |n| chars[n]);
            let is_mark = *c == '{' && matches!(before, '~' | '^' | '_');
            let is_raised = open.iter().any(|m| *m != '~');
            match c {
                '{' if is_mark => {
                    if (before != '~' && is_raised) || chars.get(n + 1) == Some(&'}') {
                        return true;
                    }
                    open.push(before);
                }
                '{' | '\t' if !open.is_empty() => return true,
                '}' if !open.is_empty() => {
                    open.pop();
                }
                _ => {}
            }
        }
        !open.is_empty()
    };
    (has_tab && style.across != -1) || text.split('\n').any(marked)
}

/// Counts the characters since the last mark, as a tab goes to the next fourth column from there.
#[derive(Default)]
struct Columns {
    from: f64,
    count: usize,
}

impl Columns {
    /// Where a tab ends. It is as wide as in a text that is not raised.
    fn tab(&mut self, wide: f64) -> f64 {
        let column = (self.count / 4 + 1) * 4 - 1;
        self.count = column + 1;
        self.from + (column as f64 * UNITS + SPACE) * wide
    }
}

/// How wide a space is.
const SPACE: f64 = 16.0;

/// Writes out the characters that KiCad has names for, as they mean something in its files.
pub(crate) fn without_names(text: &str) -> String {
    const NAMES: [(&str, &str); 12] = [
        ("{slash}", "/"),
        ("{backslash}", "\\"),
        ("{dblquote}", "\""),
        ("{quote}", "'"),
        ("{lt}", "<"),
        ("{gt}", ">"),
        ("{colon}", ":"),
        ("{bar}", "|"),
        ("{space}", " "),
        ("{return}", "\n"),
        ("{tab}", "\t"),
        ("{brace}", "{"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // `~{slash}` is the word slash with a bar over it.
        let is_marked = out.ends_with(['~', '^', '_']);
        let known = NAMES.iter().find(|(name, _)| rest.starts_with(name));
        match known.filter(|_| !is_marked) {
            Some((name, char)) => {
                out.push_str(char);
                rest = &rest[name.len()..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// The lines of a text around the point that holds it, with Y pointing up. An error is a
/// character that the font does not have.
pub(crate) fn lines(text: &str, style: &Style) -> Result<Vec<Vec<P>>, char> {
    let (sx, sy) = (style.width / UNITS, style.height / UNITS);
    // A break at the very end starts no other line.
    let text = text.strip_suffix('\n').unwrap_or(text);
    let rows: Vec<&str> = text.split('\n').collect();
    let step = style.height * 1.61;
    // KiCad 6 takes a line for as high as its letters, and has it a little further up.
    let (line, up) = match style.producer {
        6 => (style.height, style.height * 2.0 / 21.0),
        _ => (style.height * 1.17, 0.052 * style.placed_by),
    };
    let tall = line + step * (rows.len() - 1) as f64;
    // Where the first line stands, with Y pointing down.
    let top = style.height
        - up
        - match style.down {
            -1 => 0.0,
            0 => tall / 2.0,
            _ => tall,
        };
    let mut out = Vec::new();
    for (n, row) in rows.iter().enumerate() {
        let items = items(row);
        let mut wide = 0.0;
        let mut columns = Columns::default();
        for item in &items {
            match item {
                Item::Char(c, raise) => {
                    let glyph = glyph(*c).ok_or(*c)?;
                    wide += (glyph.to - glyph.from) * size_of(*raise) * sx;
                    columns.count += 1;
                }
                Item::Tab => wide = columns.tab(sx),
                Item::NewPart => {
                    columns = Columns {
                        from: wide,
                        count: 0,
                    }
                }
                Item::BarFrom | Item::BarTo => {}
            }
        }
        let side = match style.producer {
            6 => style.placed_by * 0.65,
            _ => style.placed_by / 1.52,
        };
        let mut x = match style.across {
            -1 => side,
            0 => -wide / 2.0,
            _ => -wide - side,
        };
        // KiCad 6 counts the lean of the letters as a part of the width.
        if style.producer == 6 && style.is_italic {
            x += style.height
                * match style.across {
                    -1 => 0.010_87,
                    0 => -0.088_73,
                    _ => -0.188_3,
                };
        }
        let y = top + step * n as f64;
        // Italic letters lean by an eighth of how far they are above their own line, and bars do
        // not.
        let lean = |x: f64, up: f64| match style.is_italic {
            true => x + up / 8.0,
            false => x,
        };
        let mut bars = Vec::new();
        let mut columns = Columns { from: x, count: 0 };
        for item in items {
            match item {
                Item::BarFrom => bars.push(x),
                Item::Tab => x = columns.tab(sx),
                Item::NewPart => columns = Columns { from: x, count: 0 },
                Item::BarTo => {
                    let from = bars.pop().unwrap_or(x);
                    // Those of KiCad 6 are a little higher and as wide as the letters.
                    let (up, trim) = match style.producer {
                        6 => (style.height * 1.234_7, 0.0),
                        _ => (style.height * 1.23, style.width * 0.1),
                    };
                    let at = |x: f64| (x, up - y);
                    out.push(vec![at(from + trim), at(x - trim)]);
                }
                Item::Char(c, raise) => {
                    let glyph = glyph(c).ok_or(c)?;
                    let size = size_of(raise);
                    let up = match raise {
                        Raise::No => 0.0,
                        Raise::Up => style.height * 0.28,
                        Raise::Down => style.height * -0.12,
                    };
                    for line in &glyph.lines {
                        let at = |(gx, gy): &P| {
                            // The letters stand one unit below where the line is.
                            let own = -(gy + 1.0) * size * sy;
                            let x = x + (gx - glyph.from) * size * sx;
                            (lean(x, own), up + own - y)
                        };
                        out.push(line.iter().map(at).collect());
                    }
                    x += (glyph.to - glyph.from) * size * sx;
                    columns.count += 1;
                }
            }
        }
    }
    Ok(out)
}

fn size_of(raise: Raise) -> f64 {
    match raise {
        Raise::No => 1.0,
        _ => 0.8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_has_what_boards_use() {
        for c in (' '..='~').chain("µΩ±°²³éÄñßжЖλπ→≤∞€".chars()) {
            assert!(glyph(c).is_some(), "{c}");
        }
        assert!(glyph('漢').is_none());
        // Every line of the data is read, and all are different characters.
        let all = include_str!("../font/newstroke.txt").lines();
        assert_eq!(all.filter(|l| l.contains(' ')).count(), 2_526);
    }

    #[test]
    fn names_of_characters_are_written_out() {
        for (text, out) in [
            ("a{slash}b", "a/b"),
            ("{lt}{colon}{gt}", "<:>"),
            ("~{slash}", "~{slash}"),
            ("{unknown} {", "{unknown} {"),
            ("plain", "plain"),
        ] {
            assert_eq!(without_names(text), out);
        }
    }

    #[test]
    fn brackets_that_do_not_match_are_only_brackets() {
        let style = Style {
            producer: 9,
            height: 1e6,
            width: 1e6,
            pen: 1e5,
            placed_by: 1e5,
            is_italic: false,
            across: 0,
            down: 0,
        };
        for text in [
            "}",
            "{}",
            "~{",
            "a}b{",
            "~{a^{b}_{c}}",
            "",
            "\n\n",
            "~",
            "^{",
            "}}}~{~{x}",
        ] {
            assert!(lines(text, &style).is_ok(), "{text}");
        }
        assert_eq!(lines("a漢", &style), Err('漢'));
        // The word with the bar has one more line than without it.
        let count = |text: &str| lines(text, &style).unwrap().len();
        assert_eq!(count("~{RST}"), count("RST") + 1);
    }
}
