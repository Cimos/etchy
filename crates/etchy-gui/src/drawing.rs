//! A schematic sheet from SVG to pixels.
//!
//! KiCad or altium_monkey made the SVG, but what is in it comes from the design, which may
//! be anyone's. So only what the two really write is accepted, nothing outside the file is
//! ever read, and size and work have limits.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{bail, Context as _};
use eframe::egui;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, roxmltree, ImageHrefResolver, ImageKind, Options};

/// Elements in one drawing, with those that `<use>` repeats counted each time. The largest
/// sheet of KiCad's demos has 90,000.
const MAX_ELEMENTS: u64 = 2_000_000;
/// The largest number in a drawing. Real ones have none over 34,000. With an arc of a huge
/// radius `usvg` never ends, and with places far away `tiny-skia` ends the whole program.
const MAX_NUMBER: f64 = 1_000_000.0;
/// How many times its own size a drawing may reach, for the same reason: numbers that are
/// fine by themselves can be scaled up.
const MAX_REACH: f32 = 100.0;
/// Wider or higher than any sheet, in mm.
const MAX_SIDE: f64 = 5_000.0;
/// The pixels of all pictures on one sheet together.
const MAX_PICTURE: u64 = 100_000_000;
/// The bytes of all pictures, counted again wherever one is repeated.
const MAX_PICTURE_BYTES: u64 = 256 * 1024 * 1024;
/// Groups that need a canvas of their own, such as those that are cut off, and how many of
/// them may be inside each other. Real drawings have a few, and none inside another.
const MAX_LAYERS: usize = 1_000;
const MAX_LAYERS_DEEP: usize = 4;
/// Elements inside each other. Real drawings have under 20, and `usvg` runs out of stack at
/// some 1,000, which would end the whole program.
const MAX_DEEP: u32 = 100;
/// The most that is drawn at once, for each side.
pub(crate) const MAX_PIXELS: u32 = 4096;

/// Every element that KiCad 9 and 10 and altium_monkey write.
const KNOWN: [&str; 20] = [
    "svg",
    "g",
    "path",
    "line",
    "polyline",
    "polygon",
    "rect",
    "circle",
    "ellipse",
    "image",
    "symbol",
    "use",
    "defs",
    "clipPath",
    "linearGradient",
    "radialGradient",
    "stop",
    "title",
    "desc",
    // KiCad has each text as lines too, and this one without colour, to be searched.
    "text",
];

/// Every attribute that they write. Without filters, masks, markers and the like, what is
/// drawn is what [`check_places`] looks at.
const KNOWN_ATTRIBUTES: [&str; 49] = [
    "class",
    "clip-path",
    "color-interpolation",
    "cx",
    "cy",
    "d",
    "dominant-baseline",
    "fill",
    "fill-opacity",
    "fill-rule",
    "font-size",
    "gradientUnits",
    "height",
    "href",
    "id",
    "lengthAdjust",
    "offset",
    "opacity",
    "overflow",
    "points",
    "preserveAspectRatio",
    "r",
    "rx",
    "ry",
    "space",
    "spreadMethod",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "style",
    "text-anchor",
    "textLength",
    "transform",
    "version",
    "viewBox",
    "width",
    "x",
    "x1",
    "x2",
    "y",
    "y1",
    "y2",
];

/// The same inside `style`.
const KNOWN_STYLES: [&str; 10] = [
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-dasharray",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-opacity",
    "stroke-width",
    "white-space",
];

/// A drawn sheet, ready to be shown at any size.
pub(crate) struct Page {
    /// Width and height.
    pub size_mm: (f64, f64),
    tree: usvg::Tree,
}

impl Page {
    /// `size_mm` is the size of the sheet if the SVG has none in mm itself.
    pub fn parse(svg: &[u8], size_mm: Option<(f64, f64)>) -> anyhow::Result<Self> {
        guarded(|| Self::parse_unguarded(svg, size_mm))?
    }

    fn parse_unguarded(svg: &[u8], size_mm: Option<(f64, f64)>) -> anyhow::Result<Self> {
        let text = std::str::from_utf8(svg).context("the drawing is not text")?;
        let options = roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 4 * MAX_ELEMENTS as u32,
            ..Default::default()
        };
        let document = roxmltree::Document::parse_with_options(text, options)
            .context("the drawing can't be read")?;
        check(&document)?;
        let size_mm = match (own_size(&document), size_mm) {
            (Some(size), _) | (None, Some(size)) => size,
            (None, None) => bail!("the drawing has no size"),
        };
        let fits = |side: f64| side > 0.0 && side <= MAX_SIDE;
        if !fits(size_mm.0) || !fits(size_mm.1) {
            bail!("the drawing is {:.0} x {:.0} mm", size_mm.0, size_mm.1);
        }
        let tree = usvg::Tree::from_xmltree(&document, &options_with_no_files())
            .context("the drawing can't be read")?;
        let reach = MAX_REACH * tree.size().width().max(tree.size().height());
        let mut layers = MAX_LAYERS;
        let start = Transform::identity();
        check_places(tree.root(), start, reach, MAX_LAYERS_DEEP, &mut layers)?;
        Ok(Self { size_mm, tree })
    }

    /// The part from `min` to `max`, in mm, on `background`. Nothing is outside the sheet.
    pub fn render(
        &self,
        min: (f64, f64),
        max: (f64, f64),
        pixels: [u32; 2],
        background: egui::Color32,
    ) -> anyhow::Result<egui::ColorImage> {
        guarded(|| self.render_unguarded(min, max, pixels, background))
    }

    fn render_unguarded(
        &self,
        min: (f64, f64),
        max: (f64, f64),
        pixels: [u32; 2],
        background: egui::Color32,
    ) -> egui::ColorImage {
        let [w, h] = pixels.map(|side| side.clamp(1, MAX_PIXELS));
        let mut pixmap = Pixmap::new(w, h).expect("neither side is 0");
        let [r, g, b, a] = background.to_srgba_unmultiplied();
        pixmap.fill(resvg::tiny_skia::Color::from_rgba8(r, g, b, a));
        let size = self.tree.size();
        // From the units of the SVG to mm, and from there to pixels.
        let scale = |own: f32, mm: f64, from: f64, to: f64, pixels: u32| {
            let per_mm = f64::from(pixels) / (to - from).max(1e-6);
            let move_by = -from * per_mm;
            ((mm / f64::from(own) * per_mm) as f32, move_by as f32)
        };
        let (sx, tx) = scale(size.width(), self.size_mm.0, min.0, max.0, w);
        let (sy, ty) = scale(size.height(), self.size_mm.1, min.1, max.1, h);
        let transform = Transform::from_row(sx, 0.0, 0.0, sy, tx, ty);
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());
        egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], pixmap.data())
    }
}

/// `resvg` stops with a panic on a few damaged drawings. That ends the work on this sheet and
/// nothing else, since nothing that it changed is used again.
fn guarded<T>(work: impl FnOnce() -> T) -> anyhow::Result<T> {
    let work = std::panic::AssertUnwindSafe(work);
    std::panic::catch_unwind(work).map_err(|_| anyhow::anyhow!("the drawing is damaged"))
}

/// Never opens a file. `usvg` would follow a link to one by itself.
fn options_with_no_files() -> Options<'static> {
    let left = std::sync::Mutex::new((MAX_PICTURE, MAX_PICTURE_BYTES));
    Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(move |_, data: Arc<Vec<u8>>, _| {
                let pixels = png_pixels(&data)?;
                let mut left = left.lock().ok()?;
                let bytes = left.1.checked_sub(data.len() as u64)?;
                *left = (left.0.checked_sub(pixels)?, bytes);
                Some(ImageKind::PNG(data))
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    }
}

/// How many pixels a PNG says that it has. `None` for any other picture.
fn png_pixels(data: &[u8]) -> Option<u64> {
    let header = data.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    if header.get(4..8)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some(u64::from(number(8)?) * u64::from(number(12)?))
}

/// Refuses a place that is `reach` or more away, and too many layers. `above` is how
/// everything around the group is moved, put together as `resvg` does it. `deep` is how many
/// may still be inside this group and `left` how many in the rest of the drawing.
fn check_places(
    group: &usvg::Group,
    above: Transform,
    reach: f32,
    deep: usize,
    left: &mut usize,
) -> anyhow::Result<()> {
    let near = |area: usvg::Rect| {
        let sides = [area.left(), area.top(), area.right(), area.bottom()];
        sides.iter().all(|side| side.abs() <= reach)
    };
    const FAR: &str = "the drawing has something far outside the sheet";
    let mut deep = deep;
    let moved = above.pre_concat(group.transform());
    if !group.filters().is_empty() || group.mask().is_some() {
        bail!("the drawing has a filter or a mask");
    }
    // KiCad has an empty one for each text.
    if group.should_isolate() && group.has_children() {
        let one_less = deep.checked_sub(1).zip(left.checked_sub(1));
        (deep, *left) = one_less.context("the drawing has too many layers")?;
    }
    if let Some(clip) = group.clip_path() {
        // It is one rectangle, in the units of this group.
        for node in clip.root().children() {
            let area = match node {
                usvg::Node::Path(path) => path.stroke_bounding_box(),
                node => node.bounding_box(),
            };
            let area = area.and_then(|area| area.transform(moved));
            if !area.is_some_and(near) {
                bail!(FAR);
            }
        }
    }
    for node in group.children() {
        let area = match node {
            usvg::Node::Group(group) => {
                check_places(group, moved, reach, deep, left)?;
                continue;
            }
            // Also for a line, which has no area.
            usvg::Node::Path(path) => path.abs_stroke_bounding_box(),
            node => node.abs_bounding_box(),
        };
        if !area.is_some_and(near) {
            bail!(FAR);
        }
    }
    Ok(())
}

/// Both tools cut things off with one rectangle and nothing else. Clips of clips, or moved
/// ones, could hide places from [`check_places`] or grow without end.
fn check_clip(clip: &roxmltree::Node) -> anyhow::Result<()> {
    let has_only = |node: &roxmltree::Node, names: &[&str]| {
        let mut attributes = node.attributes();
        attributes.all(|a| names.contains(&a.name()))
    };
    let inside: Vec<_> = clip.children().filter(|n| n.is_element()).collect();
    let plain = match inside[..] {
        [] => true,
        [rect] => {
            rect.tag_name().name() == "rect"
                && has_only(&rect, &["x", "y", "width", "height"])
                && !rect.children().any(|n| n.is_element())
        }
        _ => false,
    };
    if !plain || !has_only(clip, &["id"]) {
        bail!("the drawing has a clip that neither tool writes");
    }
    Ok(())
}

/// Whether any number in an attribute is over [`MAX_NUMBER`]. A colour is no number.
fn has_huge_number(value: &str) -> bool {
    let bytes = value.as_bytes();
    // How far the bytes from `at` are of one kind.
    let run = |at: usize, is: fn(&u8) -> bool| {
        let rest = bytes.get(at..).unwrap_or_default();
        at + rest.iter().take_while(|b| is(b)).count()
    };
    let digits = |at| run(at, u8::is_ascii_digit);
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'#' {
            at = run(at, |b| !b.is_ascii_whitespace() && !b";,)".contains(b));
            continue;
        }
        if !bytes[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let mut end = digits(at);
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'-' | b'+')));
            let power = digits(end + 1 + sign);
            if power > end + 1 + sign {
                end = power;
            }
        }
        if value[at..end].parse().is_ok_and(|n: f64| n > MAX_NUMBER) {
            return true;
        }
        at = end;
    }
    false
}

fn is_plain_name(name: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.:".contains(&b);
    !name.is_empty() && name.bytes().all(plain)
}

/// Refuses elements that neither tool writes, and more of them than etchy draws.
fn check(document: &roxmltree::Document) -> anyhow::Result<()> {
    // The element of each id, and how many have it.
    let mut by_id: HashMap<&str, (roxmltree::Node, u32)> = HashMap::new();
    for node in document.descendants() {
        if let Some(id) = node.attribute("id") {
            by_id.entry(id).or_insert((node, 0)).1 += 1;
        }
    }
    // From the last to the first, so that what is inside an element is counted before it.
    // What a `<use>` repeats may come later or be around it, so these go by hand.
    // The elements and the bytes of pictures in each, itself included.
    let mut own: HashMap<roxmltree::NodeId, (u64, u64)> = HashMap::new();
    let mut uses = Vec::new();
    let nodes: Vec<roxmltree::Node> = document.descendants().filter(|n| n.is_element()).collect();
    let mut depth: HashMap<roxmltree::NodeId, u32> = HashMap::new();
    for node in &nodes {
        let above = node.parent().and_then(|above| depth.get(&above.id()));
        let own = above.map_or(0, |above| above + 1);
        if own > MAX_DEEP {
            bail!("the drawing has over {MAX_DEEP} elements inside each other");
        }
        depth.insert(node.id(), own);
    }
    for node in nodes.iter().rev() {
        let name = node.tag_name().name();
        if !KNOWN.contains(&name) {
            bail!("the drawing has \"{name}\", which etchy does not draw");
        }
        // `href` and `xlink:href` on one element could each be the one that counts.
        let mut names = BTreeSet::new();
        for attribute in node.attributes() {
            let name = attribute.name();
            if !names.insert(name) {
                bail!("the drawing has an element with two of \"{name}\"");
            }
            if !KNOWN_ATTRIBUTES.contains(&name) {
                bail!("the drawing has \"{name}\", which etchy does not draw");
            }
        }
        // A name with a space could be cut short by one reader and not by another.
        let clip = node.attribute("clip-path").map(|clip| {
            let name = clip.strip_prefix("url(#").and_then(|c| c.strip_suffix(')'));
            name.unwrap_or_default()
        });
        if node
            .attribute("id")
            .into_iter()
            .chain(clip)
            .any(|name| !is_plain_name(name))
        {
            bail!("the drawing has a name that neither tool writes");
        }
        let style = node.attribute("style").unwrap_or_default();
        for part in style.split(';').filter(|part| !part.trim().is_empty()) {
            let name = part.split(':').next().unwrap_or_default().trim();
            if !KNOWN_STYLES.contains(&name) {
                bail!("the drawing has the style \"{name}\", which etchy does not draw");
            }
        }
        // Names and the bytes of a picture have digits too, and are no numbers.
        let is_name = |name: &str| matches!(name, "id" | "class" | "href");
        let mut numbers = node.attributes().filter(|a| !is_name(a.name()));
        if numbers.any(|a| has_huge_number(a.value())) {
            bail!("the drawing has a number that no sheet has");
        }
        if name == "clipPath" {
            check_clip(node)?;
        }
        if node.has_attribute("clip-path") && name != "g" {
            bail!("the drawing has a clip that neither tool writes");
        }
        let inside = node.children().filter(|n| n.is_element());
        let link = node.attributes().find(|a| a.name() == "href");
        let picture = match name {
            "image" => link.map_or(0, |link| link.value().len() as u64),
            _ => 0,
        };
        let count = inside.map(|n| own[&n.id()]);
        let count = count.fold((1, picture), |sum, n| (sum.0 + n.0, sum.1 + n.1));
        own.insert(node.id(), count);
        if name == "use" {
            uses.push(*node);
        }
    }
    let mut all = own
        .get(&document.root_element().id())
        .copied()
        .unwrap_or_default();
    for node in &uses {
        let link = node.attributes().find(|a| a.name() == "href");
        let Some(name) = link.and_then(|a| a.value().strip_prefix('#')) else {
            bail!("the drawing repeats something without saying what");
        };
        if !is_plain_name(name) {
            bail!("the drawing has a name that neither tool writes");
        }
        let Some((target, 1)) = by_id.get(name) else {
            bail!("the drawing repeats a part that is not there or not the only one");
        };
        // Repeats of repeats grow without end, and neither tool writes them.
        if target.descendants().any(|n| n.tag_name().name() == "use") {
            bail!("the drawing repeats a part that repeats another");
        }
        let more = own[&target.id()];
        all = (all.0.saturating_add(more.0), all.1.saturating_add(more.1));
        if all.0 > MAX_ELEMENTS || all.1 > MAX_PICTURE_BYTES {
            break;
        }
    }
    if all.0 > MAX_ELEMENTS {
        bail!("the drawing has over {MAX_ELEMENTS} elements");
    }
    // This is before any picture is decoded.
    if all.1 > MAX_PICTURE_BYTES {
        bail!("the pictures on the sheet are too large");
    }
    Ok(())
}

/// `width="297.0022mm"`, as KiCad writes it.
fn own_size(document: &roxmltree::Document) -> Option<(f64, f64)> {
    let root = document.root_element();
    let mm = |name: &str| root.attribute(name)?.strip_suffix("mm")?.parse().ok();
    Some((mm("width")?, mm("height")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    const START: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"
        xmlns:xlink="http://www.w3.org/1999/xlink" width="40mm" height="20mm" viewBox="0 0 40 20">"#;

    fn page(inside: &str) -> anyhow::Result<Page> {
        Page::parse(format!("{START}{inside}</svg>").as_bytes(), None)
    }

    fn error(inside: &str) -> String {
        match page(inside) {
            Ok(_) => String::new(),
            Err(e) => format!("{e:#}"),
        }
    }

    fn whole(page: &Page) -> egui::ColorImage {
        page.render((0.0, 0.0), page.size_mm, [160, 80], Color32::WHITE)
            .unwrap()
    }

    #[test]
    fn a_line_is_where_it_should_be() {
        let line = r#"<path d="M10 5 L20 5" stroke="black" stroke-width="1"/>"#;
        let page = page(line).unwrap();
        assert_eq!(page.size_mm, (40.0, 20.0));
        // 4 pixels for each mm.
        let image = whole(&page);
        let black = |x: usize, y: usize| image[(x, y)] == Color32::BLACK;
        assert!(black(41, 20) && black(78, 20) && black(60, 19));
        assert!(!black(38, 20) && !black(82, 20) && !black(60, 24) && !black(60, 15));
        // The same line in a closer look at a part of the sheet, 16 pixels for each mm.
        let image = page.render((8.0, 4.0), (18.0, 9.0), [160, 80], Color32::WHITE);
        let image = image.unwrap();
        let black = |x: usize, y: usize| image[(x, y)] == Color32::BLACK;
        assert!(black(33, 16) && black(159, 16) && black(100, 22) && black(100, 9));
        assert!(!black(30, 16) && !black(100, 25) && !black(100, 6));
    }

    #[test]
    fn a_drawing_in_its_own_units_gets_the_size_of_the_sheet() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"
            viewBox="0 0 4000 2000"><rect x="2000" y="1000" width="1000" height="500"/></svg>"#;
        assert!(Page::parse(svg.as_bytes(), None).is_err());
        let page = Page::parse(svg.as_bytes(), Some((40.0, 20.0))).unwrap();
        let image = whole(&page);
        assert_eq!(image[(81, 41)], Color32::BLACK);
        assert_eq!(image[(118, 58)], Color32::BLACK);
        assert_eq!(image[(78, 41)], Color32::WHITE);
        assert_eq!(image[(122, 58)], Color32::WHITE);
    }

    /// 1 x 1 pixel, red.
    const RED: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

    #[test]
    fn a_picture_in_the_file_is_drawn_and_one_outside_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("red.png");
        let draw = |link: &str| {
            let image =
                format!(r#"<image x="0" y="0" width="40" height="20" xlink:href="{link}"/>"#);
            whole(&page(&image).unwrap())[(80, 40)]
        };
        let inside = format!("data:image/png;base64,{RED}");
        assert_eq!(draw(&inside), Color32::RED);
        let red = image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0]));
        red.save(&file).unwrap();
        for link in [
            file.display().to_string(),
            format!("file://{}", file.display()),
        ] {
            assert_eq!(draw(&link), Color32::WHITE, "{link}");
        }
        // Nor is another drawing inside it, which could do all of this again.
        let nested = "data:image/svg+xml;utf8,&lt;svg/&gt;";
        assert_eq!(draw(nested), Color32::WHITE);
    }

    #[test]
    fn a_picture_that_says_it_is_huge_is_left_out() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 1, 0, 0, 0, 1, 0, 0]);
        assert_eq!(png_pixels(&png), Some(1 << 32));
        assert_eq!(png_pixels(&png[..20]), None);
        assert_eq!(png_pixels(b"GIF89a"), None);
    }

    #[test]
    fn repeated_pictures_are_counted_before_they_are_read() {
        let picture = format!("data:image/png;base64,{RED}{}", "A".repeat(1_000_000));
        let symbol = format!(
            r#"<symbol id="s"><image width="4" height="4" xlink:href="{picture}"/></symbol>"#
        );
        let one = r##"<use xlink:href="#s"/>"##;
        assert_eq!(error(&(symbol.clone() + &one.repeat(3))), "");
        let error = error(&(symbol + &one.repeat(300)));
        assert_eq!(error, "the pictures on the sheet are too large");
        for ids in [
            "<g id=\"s\"/><g id=\"s \"/>",
            "<g id=\"s\"/>",
            "<g id=\"\"/>",
        ] {
            for link in ["#s ", "# s", "#", "#s\u{a0}"] {
                let both = format!(r#"{ids}<use xlink:href="{link}"/>"#);
                assert!(!super::tests::error(&both).is_empty(), "{both}");
            }
        }
        // Which of two is meant can be read in two ways.
        for link in [
            r##"href="#s" xlink:href="#t""##,
            r##"xlink:href=" #s""##,
            r##"xlink:href="other.svg#s""##,
            "",
        ] {
            let both = format!(r#"<g id="s"/><g id="t"/><use {link}/>"#);
            assert!(!super::tests::error(&both).is_empty(), "{link}");
        }
        let twice = r##"<g id="s"/><g id="s"/><use xlink:href="#s"/>"##;
        assert!(super::tests::error(twice).contains("not the only one"));
    }

    #[test]
    fn elements_deep_inside_each_other_are_refused() {
        let nested = |n: usize| "<g>".repeat(n) + &"</g>".repeat(n);
        assert_eq!(error(&nested(50)), "");
        let error = error(&nested(500));
        assert_eq!(error, "the drawing has over 100 elements inside each other");
    }

    #[test]
    fn repeats_do_not_grow_without_end() {
        let mut inside = r#"<defs><g id="a0"><rect width="1" height="1"/></g>"#.to_string();
        for n in 1..30 {
            let twice = format!(r##"<use xlink:href="#a{}"/>"##, n - 1).repeat(2);
            inside += &format!(r#"<g id="a{n}">{twice}</g>"#);
        }
        inside += r##"</defs><use xlink:href="#a29"/>"##;
        assert!(error(&inside).contains("repeats a part that repeats another"));

        let rects = r#"<rect width="1" height="1"/>"#.repeat(3000);
        let one = r##"<use xlink:href="#s"/>"##;
        let uses = one.repeat(1000);
        let many = format!(r#"<symbol id="s">{rects}</symbol>{uses}"#);
        assert!(error(&many).contains("over 2000000 elements"));
        let few = format!(r#"<symbol id="s">{rects}</symbol>{}"#, one.repeat(10));
        assert_eq!(error(&few), "");
    }

    #[test]
    fn only_a_plain_clip_is_accepted() {
        let clip = |start: &str, inside: &str| {
            let rest = r##"<g clip-path="url(#c)"><rect width="9" height="9"/></g>"##;
            error(&format!(
                r#"<clipPath id="c"{start}>{inside}</clipPath>{rest}"#
            ))
        };
        let rect = r#"<rect x="1" y="1" width="5" height="5"/>"#;
        assert_eq!(clip("", rect), "");
        assert_eq!(clip("", ""), "");
        for (start, inside) in [
            (" transform=\"scale(9)\"", rect),
            (" clipPathUnits=\"objectBoundingBox\"", rect),
            (" clip-path=\"url(#d)\"", rect),
            ("", r#"<rect width="5" height="5" transform="scale(9)"/>"#),
            ("", r##"<rect width="5" height="5" clip-path="url(#d)"/>"##),
            ("", r##"<use xlink:href="#d"/>"##),
            ("", "<g/>"),
            ("", &rect.repeat(2)),
        ] {
            assert!(clip(start, inside).contains("clip"), "{start} {inside}");
        }
        for other in [
            r##"<rect width="5" height="5" clip-path="url(#c)"/>"##,
            r##"<g style="clip-path:url(#c)"/>"##,
        ] {
            assert!(!error(other).is_empty(), "{other}");
        }
        // A symbol that is moved has another idea of where it is than what is drawn.
        for place in ["", r#" transform="scale(100000)""#] {
            let symbol = format!(
                r##"<clipPath id="c"><rect x="900" width="9" height="9"/></clipPath>
                <symbol id="s" viewBox="0 0 9 9"><g clip-path="url(#c)"><rect width="9" height="9"/></g>
                </symbol><use xlink:href="#s" width="9" height="9"{place}/>"##
            );
            assert_eq!(error(&symbol).contains("far outside"), !place.is_empty());
        }
        // The clip has the units of the group that it is for.
        let moved = r##"<clipPath id="c"><rect width="900000" height="5"/></clipPath>
            <g transform="scale(0.00001)"><g clip-path="url(#c)"><rect width="9" height="9"/></g></g>"##;
        assert_eq!(error(moved), "");
        let far = moved.replace("0.00001", "1");
        assert!(error(&far).contains("far outside"));
    }

    #[test]
    fn layers_have_a_limit() {
        let start = r#"<g opacity="0.5"><rect width="9" height="9"/><rect width="3" height="3"/>"#;
        let nested = |deep: usize| start.repeat(deep) + &"</g>".repeat(deep);
        assert_eq!(error(&nested(4)), "");
        assert!(error(&nested(5)).contains("too many layers"));
        assert_eq!(error(&nested(1).repeat(1000)), "");
        assert!(error(&nested(1).repeat(1001)).contains("too many layers"));
    }

    #[test]
    fn what_no_tool_writes_is_refused() {
        for name in [
            "filter",
            "mask",
            "pattern",
            "script",
            "foreignObject",
            "style",
        ] {
            let error = error(&format!("<{name}/>"));
            assert!(error.contains(&format!("\"{name}\"")), "{error}");
        }
        for attribute in [
            r#"filter="blur(9999)""#,
            r##"mask="url(#m)""##,
            r##"marker-end="url(#m)""##,
            r#"style="filter:blur(9)""#,
            r#"style="fill:red; mix-blend-mode:multiply""#,
            r##"style="clip-path:url(#c)""##,
        ] {
            let error = error(&format!(
                "<g {attribute}><rect width=\"9\" height=\"9\"/></g>"
            ));
            assert!(error.contains("does not draw"), "{attribute}: {error}");
        }
        for broken in ["<g>", "</g>", "<", "&x;"] {
            assert!(!error(broken).is_empty(), "{broken}");
        }
        assert!(Page::parse(b"\xff", None).is_err());
        assert!(Page::parse(b"", None).is_err());
        let huge = START.replace("40mm", "99999mm") + "</svg>";
        assert!(Page::parse(huge.as_bytes(), None).is_err());
        let none = START.replace("40mm", "0mm") + "</svg>";
        assert!(Page::parse(none.as_bytes(), None).is_err());
    }

    #[test]
    fn huge_numbers_are_found() {
        for (value, huge) in [
            ("M1 2 L-3.5.5e3", false),
            ("1000000", false),
            ("1000001", true),
            ("M1e38", true),
            ("1e6", false),
            ("1.1e6", true),
            ("A9e+9 2", true),
            ("5e-99", false),
            ("99999999999999999999999", true),
            ("fill:#99999999; stroke:#1e9999", false),
            ("fill:#840000;stroke-width:9999999", true),
            ("1e", false),
            ("e5", false),
            ("\u{e9}7\u{e9}", false),
        ] {
            assert_eq!(has_huge_number(value), huge, "{value}");
        }
    }

    #[test]
    fn what_is_far_outside_the_sheet_is_refused() {
        for inside in [
            r#"<path d="M0 0 A1e38 2 0 0 1 9 9"/>"#,
            r#"<g transform="scale(1000000)"><path d="M0 0 L900000 9"/></g>"#,
            r#"<path d="M0 0 L9 9" stroke="red" stroke-width="900000"/>"#,
            // A level line has no height.
            r#"<path d="M0 5 L900000 5" stroke="red" stroke-width="0.1"/>"#,
            r#"<path d="M0 5 L900000 5" fill="red"/>"#,
            r##"<clipPath id="c"><rect x="900000" width="9" height="9"/></clipPath>
                <g clip-path="url(#c)"><rect width="9" height="9"/></g>"##,
        ] {
            assert!(!error(inside).is_empty(), "{inside}");
        }
        assert_eq!(error(r#"<path d="M-20 0 L60 9" stroke="red"/>"#), "");
    }

    /// Changes a few bytes of `svg` in `count` ways, and draws whatever can still be read.
    fn survives(svg: &[u8], count: u32) {
        const PIECES: [&str; 12] = [
            "-",
            "1e38",
            "NaN",
            "0",
            "99999999999",
            "\"",
            "<",
            "/>",
            "#a",
            "e",
            ".",
            "none",
        ];
        let mut seed = 1u64;
        let mut random = |below: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % below.max(1)
        };
        for _ in 0..count {
            let mut changed = svg.to_vec();
            for _ in 0..=random(3) {
                let at = random(changed.len());
                let end = (at + random(8)).min(changed.len());
                let piece = PIECES[random(PIECES.len())].bytes();
                changed.splice(at..end, piece);
            }
            if let Ok(page) = Page::parse(&changed, Some((40.0, 20.0))) {
                let (w, h) = page.size_mm;
                let _ = page.render((0.0, 0.0), (w, h), [64, 32], Color32::WHITE);
                let _ = page.render(
                    (w / 3.0, h / 3.0),
                    (w / 2.9, h / 2.9),
                    [64, 32],
                    Color32::WHITE,
                );
            }
        }
    }

    #[test]
    fn a_damaged_drawing_is_no_crash() {
        let inside = format!(
            r##"<defs><linearGradient id="b"><stop offset="0"/><stop offset="1"/></linearGradient>
            <clipPath id="c"><rect width="9" height="9"/></clipPath><symbol id="a" viewBox="0 0 2 2">
            <circle cx="1" cy="1" r="1"/></symbol></defs><g transform="rotate(-90.0 5 5) scale(1 1)"
            style="fill:none; stroke:#840000; stroke-width:0.15; stroke-linecap:round;">
            <path d="M1 1 L5 5 Q6 6 7 1 C1 2 3 4 5 6 A3 2 0 0 1 9 9 Z" stroke-dasharray="1 2"/></g>
            <g clip-path="url(#c)"><rect x="1" y="1" width="5" height="5" rx="1" fill="url(#b)"/></g>
            <use xlink:href="#a" x="3" y="3" width="4" height="4"/><polygon points="1,2 3,4 5,1"/>
            <image width="4" height="4" xlink:href="data:image/png;base64,{RED}"/>"##
        );
        let svg = format!("{START}{inside}</svg>");
        assert!(Page::parse(svg.as_bytes(), None).is_ok());
        survives(svg.as_bytes(), 3_000);
    }

    /// Drawings of real designs, if `ETCHY_TEST_SVG` names a folder of them.
    #[test]
    fn real_drawings_are_drawn_in_time() {
        let Some(folder) = std::env::var_os("ETCHY_TEST_SVG") else {
            return;
        };
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let svg = std::fs::read(&path).unwrap();
            let start = std::time::Instant::now();
            let page = Page::parse(&svg, Some((400.0, 300.0)));
            let page = page.unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
            let parsed = start.elapsed();
            let image = page.render((0.0, 0.0), page.size_mm, [1600, 1100], Color32::WHITE);
            let image = image.unwrap();
            let drawn = image
                .pixels
                .iter()
                .filter(|p| **p != Color32::WHITE)
                .count();
            println!(
                "{}: {} KB, read in {parsed:?}, all in {:?}, {drawn} pixels",
                path.display(),
                svg.len() / 1024,
                start.elapsed()
            );
        }
    }
}
