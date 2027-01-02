//! Draws SVG: a PNG every application shows, and a simplified SVG for Word.
//!
//! Word only understands a subset of SVG. The copy it gets has style sheets,
//! markers, nested transforms and text already resolved to plain outlines, so it
//! needs no fonts and looks the same as the PNG.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::fontdb::{Database, Family, ID, Query, Source, Style, Weight};
use resvg::usvg::{self, Font, FontData, FontKey, FontResolver, WriteOptions};
use skrifa::MetadataProvider;

use super::Result;

/// 300 dpi for an image placed at its natural size of 96 px per inch.
const SCALE: f32 = 3.125;
/// 300 dpi across a page; larger drawings are placed smaller anyway.
const MAX_SIDE: (f32, f32) = (2400.0, 3400.0);

pub(super) struct Drawing {
    pub png: Vec<u8>,
    /// `None` if the drawing uses something Word cannot show.
    pub svg: Option<String>,
    /// Points.
    pub width: f32,
    pub height: f32,
}

pub(super) fn draw(data: &[u8], base: Option<&Path>) -> Result<Drawing> {
    let options = usvg::Options { resources_dir: base.map(Path::to_owned), ..usvg::Options::default() };
    let mut resolvers = usvg::Resolvers::default();
    if data.starts_with(&[0x1F, 0x8B]) || data.windows(5).any(|w| w == b"<text") {
        resolvers.font = FONTS.as_ref().map_err(Clone::clone)?;
    }
    let tree =
        usvg::Tree::from_data(data, &options, &resolvers).map_err(|e| format!("cannot read SVG: {e}"))?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = SCALE.min(MAX_SIDE.0 / width).min(MAX_SIDE.1 / height);
    let side = |v: f32| (v * scale).ceil().max(1.0) as u32;
    let mut canvas = Pixmap::new(side(width), side(height)).ok_or("SVG has an unusable size")?;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut canvas.as_mut());
    let png = canvas.encode_png().map_err(|e| e.to_string())?;

    let svg = tree.to_string(&WriteOptions {
        coordinates_precision: 3,
        transforms_precision: 5,
        indent: usvg::Indent::None,
        attributes_indent: usvg::Indent::None,
        ..WriteOptions::default()
    });
    let portable = !["<pattern", "<filter", "<mask", "<image"].iter().any(|element| svg.contains(element));
    // CSS pixels are 1/96 inch.
    Ok(Drawing { png, svg: portable.then_some(svg), width: width * 0.75, height: height * 0.75 })
}

/// Parses SVG with the same fonts as [`draw`], for measuring what it shows.
pub(crate) fn tree(data: &[u8]) -> Result<usvg::Tree> {
    let resolvers =
        usvg::Resolvers { font: FONTS.as_ref().map_err(Clone::clone)?, ..usvg::Resolvers::default() };
    usvg::Tree::from_data(data, &usvg::Options::default(), &resolvers)
        .map_err(|e| format!("cannot read SVG: {e}"))
}

/// Draw and measure with the same per-user font kit, including on machines
/// without installed CJK fonts. Only SVGs with text need the font index.
static FONTS: LazyLock<Result<Fonts>> = LazyLock::new(|| {
    let mut db = Database::new();
    for data in crate::fonts::local(&crate::config::Fonts::default()).map_err(|e| e.to_string())? {
        db.load_font_data(data);
    }
    db.load_system_fonts();
    let ids = db.faces().map(|f| f.id).collect();
    Ok(Fonts { db, ids })
});

/// Families tried for Chinese text before any other font that has the glyph.
const CHINESE: &[&str] = &[
    "SimSun",
    "宋体",
    "NSimSun",
    "Songti SC",
    "STSong",
    "Noto Serif CJK SC",
    "Source Han Serif SC",
    "Noto Serif SC",
    "FandolSong",
    "AR PL UMing CN",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "PingFang SC",
    "Microsoft YaHei",
    "WenQuanYi Zen Hei",
];

/// Picks fonts like a browser: every family of the list is tried for a missing
/// glyph, where `usvg`'s own resolver would take the first font on the system.
struct Fonts {
    db: Database,
    ids: Vec<ID>,
}

impl Fonts {
    fn key(&self, id: ID) -> Option<FontKey> {
        self.ids.iter().position(|i| *i == id).map(|i| FontKey(i as u64))
    }

    fn query(&self, family: Family<'_>, font: &Font) -> Option<ID> {
        self.db.query(&Query {
            families: &[family],
            weight: Weight(font.weight()),
            stretch: font.stretch().into(),
            style: font.style().into(),
        })
    }

    fn has(&self, id: ID, c: char) -> bool {
        self.db
            .with_face_data(id, |data, index| {
                skrifa::FontRef::from_index(data, index).is_ok_and(|f| f.charmap().map(c).is_some())
            })
            .unwrap_or(false)
    }
}

fn family(f: &usvg::FontFamily) -> Family<'_> {
    match f {
        usvg::FontFamily::Serif => Family::Serif,
        usvg::FontFamily::SansSerif => Family::SansSerif,
        usvg::FontFamily::Cursive => Family::Cursive,
        usvg::FontFamily::Fantasy => Family::Fantasy,
        usvg::FontFamily::Monospace => Family::Monospace,
        usvg::FontFamily::Named(name) => Family::Name(name),
    }
}

impl FontResolver for Fonts {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        let last = ["Liberation Serif", "DejaVu Serif", "Noto Serif", "Noto Sans"].map(Family::Name);
        let named = font.families().iter().map(family).chain([Family::Serif]).chain(last);
        let id = named.into_iter().find_map(|f| self.query(f, font)).or_else(|| self.ids.first().copied())?;
        self.key(id)
    }

    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
        let unused = |id: ID| self.key(id).filter(|k| !used.contains(k) && self.has(id, c));
        let preferred = font.families().iter().map(family).chain(CHINESE.iter().map(|n| Family::Name(n)));
        if let Some(key) = preferred.filter_map(|f| self.query(f, font)).find_map(unused) {
            return Some(key);
        }
        // Any upright font of about the right weight, in a stable order.
        let mut faces: Vec<_> = self.db.faces().collect();
        faces.sort_by_key(|f| (f.style != Style::Normal, f.weight.0.abs_diff(font.weight())));
        faces.into_iter().find_map(|f| unused(f.id))
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let id = *self.ids.get(usize::try_from(key.0).ok()?)?;
        match self.db.face_source(id)? {
            (Source::Binary(data) | Source::SharedFile(_, data), index) => Some(FontData { data, index }),
            (Source::File(_), _) => {
                self.db.with_face_data(id, |data, index| FontData { data: Arc::new(data.to_vec()), index })
            }
        }
    }
}
