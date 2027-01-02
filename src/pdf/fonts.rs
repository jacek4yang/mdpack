//! Which fonts the PDF uses, and why.
//!
//! Word documents name Windows families (宋体, Times New Roman, Cambria Math).
//! mdpack never ships those. For each family the configuration names, the PDF
//! uses the family itself when it is installed or in a project font directory,
//! and otherwise the first available open substitute from a fixed list. Every
//! choice is recorded; a substitute is never reported as the family it stands
//! in for, and the `strict` profile refuses to build with one.

use serde::Serialize;
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst_kit::fonts::FontStore;

use crate::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    /// Installed fonts, project fonts and the fonts built into mdpack.
    #[default]
    System,
    /// Project fonts and built-in fonts only: the same result on any machine.
    Portable,
    /// Like `system`, but any substitution is an error.
    Strict,
}

impl Profile {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "system" => Some(Self::System),
            "portable" => Some(Self::Portable),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    /// `body`, `heading`, `emphasis`, `latin`, `mono`, `math`.
    pub role: String,
    pub requested: String,
    pub used: String,
    /// The requested family itself is used.
    pub exact: bool,
    /// Families tried, in order, before `used`.
    pub tried: Vec<String>,
    /// `system`, `project` or `builtin`.
    pub source: String,
}

#[derive(Debug)]
pub struct Families {
    pub latin: String,
    pub body: String,
    pub heading: String,
    pub emphasis: String,
    pub mono: String,
    pub math: String,
    pub choices: Vec<Choice>,
    /// Height of one "single" line of body text in em, as Word computes it
    /// from the fonts' metrics (the larger of the Latin and CJK fonts).
    pub line_em: f64,
    /// Body or heading families with no bold face. Word draws their bold
    /// text with a thicker outline; the PDF does the same.
    pub no_bold: Vec<String>,
}

/// Word's single line height of a font, in em: the Windows ascent and descent,
/// or the typographic ascent, descent and gap when those are larger.
fn line_em_of(font: &Font) -> Option<f64> {
    let f = ttf_parser::Face::parse(font.data(), font.index()).ok()?;
    let upem = f64::from(f.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let hhea = f64::from(f.ascender()) - f64::from(f.descender()) + f64::from(f.line_gap());
    let win =
        f.tables().os2.map_or(0.0, |o| f64::from(o.windows_ascender()) + f64::from(o.windows_descender()));
    let em = hhea.max(win) / upem;
    (0.8..=2.5).contains(&em).then_some(em)
}

/// Open substitutes, most similar first. Only families with an open licence.
fn substitutes(requested: &str) -> &'static [&'static str] {
    const SONG: &[&str] = &[
        "Noto Serif CJK SC",
        "Source Han Serif SC",
        "Noto Serif SC",
        "FandolSong",
        "AR PL UMing CN",
        "AR PL SungtiL GB",
        "WenQuanYi Zen Hei",
        "WenQuanYi Micro Hei",
        "Noto Sans CJK SC",
        "Droid Sans Fallback",
    ];
    const HEI: &[&str] = &[
        "Noto Sans CJK SC",
        "Source Han Sans SC",
        "Noto Sans SC",
        "FandolHei",
        "WenQuanYi Zen Hei",
        "WenQuanYi Micro Hei",
        "Droid Sans Fallback",
    ];
    const KAI: &[&str] = &[
        "LXGW WenKai",
        "AR PL UKai CN",
        "FandolKai",
        "Noto Serif CJK SC",
        "WenQuanYi Zen Hei",
        "Droid Sans Fallback",
    ];
    const FANG: &[&str] = &["FandolFang", "Noto Serif CJK SC", "WenQuanYi Zen Hei", "Droid Sans Fallback"];
    const SERIF: &[&str] =
        &["Liberation Serif", "Tinos", "TeX Gyre Termes", "Nimbus Roman", "Libertinus Serif"];
    const SANS: &[&str] = &["Liberation Sans", "Arimo", "TeX Gyre Heros", "DejaVu Sans", "Libertinus Serif"];
    const MONO: &[&str] = &["Liberation Mono", "Cousine", "DejaVu Sans Mono"];
    const MATH: &[&str] = &["STIX Two Math", "Libertinus Math", "New Computer Modern Math"];
    const CALIBRI: &[&str] = &["Carlito", "Liberation Sans", "DejaVu Sans"];
    const CAMBRIA: &[&str] = &["Caladea", "Liberation Serif", "Libertinus Serif"];
    let r = requested.to_lowercase();
    match r.as_str() {
        "宋体" | "simsun" | "nsimsun" | "新宋体" | "stsong" | "华文宋体" | "songti sc" => SONG,
        "黑体" | "simhei" | "stheiti" | "华文黑体" | "微软雅黑" | "microsoft yahei" | "heiti sc"
        | "pingfang sc" => HEI,
        "楷体" | "kaiti" | "楷体_gb2312" | "stkaiti" | "华文楷体" | "kaiti sc" => KAI,
        "仿宋" | "fangsong" | "仿宋_gb2312" | "stfangsong" => FANG,
        "times new roman" | "times" => SERIF,
        "arial" | "helvetica" => SANS,
        "consolas" | "courier new" | "courier" | "menlo" | "monaco" => MONO,
        "cambria math" => MATH,
        "calibri" => CALIBRI,
        "cambria" => CAMBRIA,
        _ => &[],
    }
}

/// Last resorts by role, all built into mdpack except the CJK ones.
fn role_defaults(role: &str) -> &'static [&'static str] {
    match role {
        "latin" => &["Libertinus Serif", "New Computer Modern"],
        "mono" => &["DejaVu Sans Mono"],
        "math" => &["New Computer Modern Math"],
        _ => &["Noto Serif CJK SC", "Noto Sans CJK SC", "WenQuanYi Zen Hei", "Droid Sans Fallback"],
    }
}

/// Fonts available to the PDF, with where each family came from.
pub struct Store {
    pub store: FontStore,
    pub sources: std::collections::HashMap<String, &'static str>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("families", &self.sources.len()).finish()
    }
}

impl Store {
    pub fn new(profile: Profile, local: Vec<Vec<u8>>) -> Self {
        let mut store = FontStore::new();
        let mut sources = std::collections::HashMap::new();
        for data in local {
            for font in Font::iter(typst::foundations::Bytes::new(data)) {
                let info = font.info().clone();
                sources.entry(info.family.to_lowercase()).or_insert("project");
                store.push((font, info));
            }
        }
        if profile != Profile::Portable {
            for (path, info) in typst_kit::fonts::system() {
                sources.entry(info.family.to_lowercase()).or_insert("system");
                store.push((path, info));
            }
        }
        for (font, info) in typst_kit::fonts::embedded() {
            sources.entry(info.family.to_lowercase()).or_insert("builtin");
            store.push((font, info));
        }
        Self { store, sources }
    }

    pub fn book(&self) -> &LazyHash<FontBook> {
        self.store.book()
    }

    pub fn font(&self, i: usize) -> Option<Font> {
        self.store.font(i)
    }

    pub fn has(&self, family: &str) -> bool {
        self.sources.contains_key(&family.to_lowercase())
    }

    /// The exact family name as the font calls itself.
    fn canonical(&self, family: &str) -> String {
        let lower = family.to_lowercase();
        self.book()
            .families()
            .find(|(f, _)| f.to_lowercase() == lower)
            .map_or_else(|| family.to_owned(), |(f, _)| f.to_owned())
    }

    pub fn families(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = self
            .book()
            .families()
            .map(|(f, _)| {
                (f.to_owned(), self.sources.get(&f.to_lowercase()).copied().unwrap_or("?").to_owned())
            })
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn choose(&self, role: &str, requested: &str) -> Choice {
        let mut tried = Vec::new();
        let exact = if self.has(requested) { requested } else { crate::fonts::alias(requested) };
        if self.has(exact) {
            let used = self.canonical(exact);
            let source = self.sources[&exact.to_lowercase()].to_owned();
            return Choice {
                role: role.into(),
                requested: requested.into(),
                used,
                exact: true,
                tried,
                source,
            };
        }
        tried.push(requested.to_owned());
        for c in substitutes(requested).iter().chain(role_defaults(role)) {
            if self.has(c) {
                let source = self.sources[&c.to_lowercase()].to_owned();
                return Choice {
                    role: role.into(),
                    requested: requested.into(),
                    used: self.canonical(c),
                    exact: false,
                    tried,
                    source,
                };
            }
            tried.push((*c).to_owned());
        }
        Choice {
            role: role.into(),
            requested: requested.into(),
            used: String::new(),
            exact: false,
            tried,
            source: String::new(),
        }
    }

    pub fn resolve(&self, cfg: &Config) -> Families {
        let roles = [
            ("latin", cfg.font.latin.as_str()),
            ("body", cfg.font.body.as_str()),
            ("heading", cfg.font.heading.as_str()),
            ("emphasis", cfg.font.emphasis.as_str()),
            ("mono", cfg.font.mono.as_str()),
            ("math", cfg.font.math.as_str()),
        ];
        let choices: Vec<Choice> = roles.iter().map(|(r, f)| self.choose(r, f)).collect();
        let get = |r: &str| choices.iter().find(|c| c.role == r).map(|c| c.used.clone()).unwrap_or_default();
        let em = |family: &str| {
            self.book()
                .select(&family.to_lowercase(), typst::text::FontVariant::default())
                .and_then(|i| self.font(i))
                .and_then(|f| line_em_of(&f))
        };
        let line_em = [em(&get("latin")), em(&get("body"))].into_iter().flatten().fold(0.0f64, f64::max);
        let mut no_bold: Vec<String> = Vec::new();
        for family in [get("body"), get("heading")] {
            let lower = family.to_lowercase();
            let mut faces = self.book().select_family(&lower).peekable();
            let has_faces = faces.peek().is_some();
            let bold =
                faces.any(|i| self.book().info(i).is_some_and(|f| f.variant.weight.to_number() >= 600));
            if has_faces && !bold && !no_bold.contains(&family) {
                no_bold.push(family);
            }
        }
        Families {
            no_bold,
            line_em: if line_em > 0.0 { line_em } else { 1.17 },
            latin: get("latin"),
            body: get("body"),
            heading: get("heading"),
            emphasis: get("emphasis"),
            mono: get("mono"),
            math: get("math"),
            choices,
        }
    }

    /// Choice for a family a template names literally.
    pub fn literal(&self, family: &str) -> Choice {
        self.choose("template", family)
    }
}

fn list(latin: &str, cjk: &str) -> String {
    let mut parts = Vec::new();
    if !latin.is_empty() {
        parts.push(format!("(name: {}, covers: \"latin-in-cjk\")", super::writer::lit(latin)));
    }
    if !cjk.is_empty() {
        parts.push(super::writer::lit(cjk));
    }
    // Symbols and anything else the chosen fonts lack.
    parts.push("\"DejaVu Sans\"".into());
    parts.push("\"New Computer Modern Math\"".into());
    format!("({})", parts.join(", "))
}

impl Families {
    pub fn body_list(&self) -> String {
        list(&self.latin, &self.body)
    }
    pub fn heading_list(&self) -> String {
        list(&self.latin, &self.heading)
    }
    pub fn emphasis_list(&self) -> String {
        list(&self.latin, &self.emphasis)
    }
    pub fn mono_list(&self) -> String {
        list(&self.mono, &self.body)
    }
    pub fn math_list(&self) -> String {
        format!("({}, {})", super::writer::lit(&self.math), super::writer::lit(&self.body))
    }
    /// A template style's font: a role (`heading`) or a literal family.
    pub fn style_list(&self, font: &str, latin: Option<&str>) -> String {
        let cjk = match font {
            "body" => &self.body,
            "heading" => &self.heading,
            "emphasis" => &self.emphasis,
            "mono" => &self.mono,
            "latin" => &self.latin,
            other => other,
        };
        let latin = match latin {
            Some("mono") => &self.mono,
            Some("latin") | None => &self.latin,
            Some(other) => other,
        };
        if font == "latin" || font == "mono" { list(cjk, &self.body) } else { list(latin, cjk) }
    }
}
