//! The DOCX container: parts, content types and relationships.
//!
//! `word/document.xml` is written while the document is being parsed. Everything
//! that is only known at the end (relationships, footnotes, media) follows it, and
//! `[Content_Types].xml` is static so that it can come first, where file type
//! detection and some readers expect it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Seek, Write};
use std::time::SystemTime;

use jiff::{Timestamp, tz::TimeZone};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::xml::escaped;
use crate::picture::{Bytes, Picture};
use crate::{Error, Result};

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WML: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

/// Namespaces for every part that holds paragraphs.
pub const NAMESPACES: &str = concat!(
    "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" ",
    "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" ",
    "xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" ",
    "xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" ",
    "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" ",
    "xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" ",
    "xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" ",
    "xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\" ",
    "mc:Ignorable=\"w14\"",
);

/// Relationships of one part. Ids are `rId1`, `rId2`, … in order of creation.
#[derive(Debug, Default)]
pub struct Relations {
    items: Vec<Relation>,
    by_target: HashMap<String, usize>,
}

#[derive(Debug)]
struct Relation {
    kind: &'static str,
    target: String,
    external: bool,
}

impl Relations {
    /// `url` must already be a valid URI reference, see [`uri`].
    pub fn hyperlink(&mut self, url: &str) -> String {
        self.add("hyperlink", url, true)
    }

    /// `name` is relative to `word/`, e.g. `media/image1.png`.
    pub fn image(&mut self, name: &str) -> String {
        self.add("image", name, false)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn add(&mut self, kind: &'static str, target: &str, external: bool) -> String {
        let key = format!("{kind} {target}");
        let next = self.items.len();
        let index = *self.by_target.entry(key).or_insert(next);
        if index == next {
            self.items.push(Relation { kind, target: target.to_owned(), external });
        }
        format!("rId{}", index + 1)
    }

    fn write(&self, out: &mut String) {
        for (i, r) in self.items.iter().enumerate() {
            let mode = if r.external { " TargetMode=\"External\"" } else { "" };
            let _ = write!(
                out,
                "<Relationship Id=\"rId{}\" Type=\"{REL}/{}\" Target=\"{}\"{mode}/>",
                i + 1,
                r.kind,
                escaped(&r.target)
            );
        }
    }
}

/// Percent-encode whatever may not stand in a URI. Word refuses to open packages
/// whose relationship targets are malformed. Existing escapes are kept.
pub fn uri(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut fragment = false;
    for (i, &b) in bytes.iter().enumerate() {
        let hex = |o: usize| bytes.get(i + o).is_some_and(u8::is_ascii_hexdigit);
        let keep = match b {
            b'%' => hex(1) && hex(2),
            b'#' => !std::mem::replace(&mut fragment, true),
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => true,
            _ => b"-._~:/?@!$&'()*+,;=".contains(&b),
        };
        if keep {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct Media {
    pub pictures: Vec<Picture>,
}

impl Media {
    /// Adds a picture and returns its index.
    pub fn add(&mut self, picture: Picture) -> usize {
        self.pictures.push(picture);
        self.pictures.len() - 1
    }

    /// Part name relative to `word/`.
    pub fn name(&self, index: usize) -> String {
        format!("media/image{}.{}", index + 1, self.pictures[index].extension)
    }

    pub fn svg_name(&self, index: usize) -> Option<String> {
        self.pictures[index].svg.as_ref().map(|_| format!("media/image{}.svg", index + 1))
    }
}

#[derive(Debug)]
pub struct Parts<'a> {
    pub info: &'a super::DocInfo,
    pub section: String,
    pub styles: String,
    pub settings: String,
    pub font_table: String,
    pub(crate) embedded: Vec<super::fonts::Embedded>,
    pub numbering: String,
    pub header: Option<String>,
    pub footer: Option<String>,
    /// Complete `<w:footnote>` elements written by the body.
    pub footnotes: String,
    pub document_relations: Relations,
    pub footnote_relations: Relations,
    pub media: Media,
}

pub struct Package<W: Write + Seek> {
    zip: ZipWriter<W>,
    time: DateTime,
    modified: Timestamp,
}

impl<W: Write + Seek> std::fmt::Debug for Package<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package").field("modified", &self.modified).finish_non_exhaustive()
    }
}

impl<W: Write + Seek> Package<W> {
    /// Writes the static parts and opens `word/document.xml`.
    ///
    /// All timestamps derive from `modified`, so equal input gives equal output.
    pub fn begin(w: W, modified: Option<SystemTime>) -> Result<Self> {
        Self::begin_with_fonts(w, modified, false)
    }

    pub(super) fn begin_with_fonts(w: W, modified: Option<SystemTime>, fonts: bool) -> Result<Self> {
        let fallback = Timestamp::from_second(315_532_800).expect("1980-01-01 is in range");
        let modified = modified.and_then(|t| Timestamp::try_from(t).ok()).unwrap_or(fallback);
        let mut package = Self { zip: ZipWriter::new(w), time: dos_time(modified), modified };
        package.part("[Content_Types].xml", &content_types(fonts))?;
        package.part("_rels/.rels", &root_relations())?;
        package.open("word/document.xml", CompressionMethod::Deflated, 0)?;
        write!(package.zip, "{XML}<w:document {NAMESPACES}><w:body>")?;
        Ok(package)
    }

    pub fn write_body(&mut self, xml: &str) -> Result<()> {
        Ok(self.zip.write_all(xml.as_bytes())?)
    }

    /// Closes the body, writes all remaining parts and returns the writer.
    pub fn finish(mut self, parts: Parts<'_>) -> Result<W> {
        write!(self.zip, "{}</w:body></w:document>", parts.section)?;

        self.part("word/_rels/document.xml.rels", &document_relations(&parts.document_relations))?;
        self.part("word/styles.xml", &parts.styles)?;
        self.part("word/settings.xml", &parts.settings)?;
        self.part("word/fontTable.xml", &parts.font_table)?;
        if !parts.embedded.is_empty() {
            let mut rels = Relations::default();
            for (i, font) in parts.embedded.into_iter().enumerate() {
                let file = format!("fonts/font{}.odttf", i + 1);
                rels.add("font", &file, false);
                self.open(&format!("word/{file}"), CompressionMethod::Deflated, font.bytes.len() as u64)?;
                self.zip.write_all(&font.bytes)?;
            }
            self.part("word/_rels/fontTable.xml.rels", &relations(&rels, ""))?;
        }
        self.part("word/numbering.xml", &parts.numbering)?;
        self.part("word/footnotes.xml", &footnotes(&parts.footnotes))?;
        if !parts.footnote_relations.is_empty() {
            self.part("word/_rels/footnotes.xml.rels", &relations(&parts.footnote_relations, ""))?;
        }
        // Always present, because the content types were written before the
        // configuration was applied; the section refers to them only when used.
        let empty = |tag| format!("{XML}<w:{tag} {NAMESPACES}><w:p/></w:{tag}>");
        self.part("word/header1.xml", &parts.header.unwrap_or_else(|| empty("hdr")))?;
        self.part("word/footer1.xml", &parts.footer.unwrap_or_else(|| empty("ftr")))?;
        self.part("docProps/core.xml", &core_properties(parts.info, self.modified))?;
        self.part("docProps/app.xml", APP_PROPERTIES)?;

        for i in 0..parts.media.pictures.len() {
            let picture = &parts.media.pictures[i];
            let method = match picture.extension {
                "bmp" | "tiff" | "emf" | "wmf" => CompressionMethod::Deflated,
                _ => CompressionMethod::Stored,
            };
            self.media(&parts.media.name(i), method, &picture.data)?;
            if let (Some(name), Some(svg)) = (parts.media.svg_name(i), &picture.svg) {
                self.media(&name, CompressionMethod::Deflated, svg)?;
            }
        }
        Ok(self.zip.finish()?)
    }

    fn open(&mut self, name: &str, method: CompressionMethod, size: u64) -> Result<()> {
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(self.time)
            .large_file(size > u64::from(u32::MAX));
        Ok(self.zip.start_file(name, options)?)
    }

    fn part(&mut self, name: &str, xml: &str) -> Result<()> {
        self.open(name, CompressionMethod::Deflated, xml.len() as u64)?;
        Ok(self.zip.write_all(xml.as_bytes())?)
    }

    fn media(&mut self, name: &str, method: CompressionMethod, data: &Bytes) -> Result<()> {
        let name = format!("word/{name}");
        match data {
            Bytes::Memory(bytes) => {
                self.open(&name, method, bytes.len() as u64)?;
                self.zip.write_all(bytes)?;
            }
            Bytes::File(path) => {
                let mut file = File::open(path).map_err(|e| Error::at(path, e))?;
                let size = file.metadata().map_err(|e| Error::at(path, e))?.len();
                self.open(&name, method, size)?;
                io::copy(&mut file, &mut self.zip).map_err(|e| Error::at(path, e))?;
            }
        }
        Ok(())
    }
}

/// MS-DOS time in UTC; the format starts in 1980.
fn dos_time(t: Timestamp) -> DateTime {
    let t = TimeZone::UTC.to_datetime(t);
    let part = |v: i8| u8::try_from(v).unwrap_or(0);
    u16::try_from(t.year())
        .ok()
        .and_then(|y| {
            DateTime::from_date_and_time(
                y,
                part(t.month()),
                part(t.day()),
                part(t.hour()),
                part(t.minute()),
                part(t.second()),
            )
            .ok()
        })
        .unwrap_or_default()
}

fn content_types(fonts: bool) -> String {
    let mut out =
        format!("{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
    for (extension, mime) in [
        ("rels", "application/vnd.openxmlformats-package.relationships+xml"),
        ("xml", "application/xml"),
        ("png", "image/png"),
        ("jpeg", "image/jpeg"),
        ("gif", "image/gif"),
        ("bmp", "image/bmp"),
        ("tiff", "image/tiff"),
        ("svg", "image/svg+xml"),
        ("emf", "image/x-emf"),
        ("wmf", "image/x-wmf"),
    ] {
        let _ = write!(out, "<Default Extension=\"{extension}\" ContentType=\"{mime}\"/>");
    }
    if fonts {
        out.push_str(r#"<Default Extension="odttf" ContentType="application/vnd.openxmlformats-officedocument.obfuscatedFont"/>"#);
    }
    for (part, kind) in [
        ("document", "document.main"),
        ("styles", "styles"),
        ("settings", "settings"),
        ("fontTable", "fontTable"),
        ("numbering", "numbering"),
        ("footnotes", "footnotes"),
        ("header1", "header"),
        ("footer1", "footer"),
    ] {
        let _ = write!(out, "<Override PartName=\"/word/{part}.xml\" ContentType=\"{WML}.{kind}+xml\"/>");
    }
    out.push_str(
        "<Override PartName=\"/docProps/core.xml\" \
         ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
         <Override PartName=\"/docProps/app.xml\" \
         ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>",
    );
    out
}

fn root_relations() -> String {
    format!(
        "{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"word/document.xml\"/>\
         <Relationship Id=\"rId2\" \
         Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" \
         Target=\"docProps/core.xml\"/>\
         <Relationship Id=\"rId3\" Type=\"{REL}/extended-properties\" Target=\"docProps/app.xml\"/>\
         </Relationships>"
    )
}

fn relations(items: &Relations, fixed: &str) -> String {
    let mut out = format!(
        "{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{fixed}"
    );
    items.write(&mut out);
    out.push_str("</Relationships>");
    out
}

fn document_relations(items: &Relations) -> String {
    let mut fixed = String::new();
    for (id, kind, target) in [
        ("rIdStyles", "styles", "styles"),
        ("rIdSettings", "settings", "settings"),
        ("rIdFontTable", "fontTable", "fontTable"),
        ("rIdNumbering", "numbering", "numbering"),
        ("rIdFootnotes", "footnotes", "footnotes"),
        ("rIdHeader", "header", "header1"),
        ("rIdFooter", "footer", "footer1"),
    ] {
        let _ = write!(fixed, "<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}.xml\"/>");
    }
    relations(items, &fixed)
}

/// The two separator notes are the ones settings.xml refers to.
fn footnotes(notes: &str) -> String {
    let separator = |id: i32, kind: &str, element: &str| {
        format!(
            "<w:footnote w:type=\"{kind}\" w:id=\"{id}\"><w:p><w:pPr>\
             <w:spacing w:before=\"0\" w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>\
             <w:r><w:{element}/></w:r></w:p></w:footnote>"
        )
    };
    format!(
        "{XML}<w:footnotes {NAMESPACES}>{}{}{notes}</w:footnotes>",
        separator(-1, "separator", "separator"),
        separator(0, "continuationSeparator", "continuationSeparator"),
    )
}

const APP_PROPERTIES: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
    "<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\">",
    "<Application>Microsoft Office Word</Application><AppVersion>16.0000</AppVersion></Properties>"
);

fn core_properties(info: &super::DocInfo, modified: Timestamp) -> String {
    let mut out = format!(
        "{XML}<cp:coreProperties \
         xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">"
    );
    let mut element = |name: &str, value: &str| {
        if !value.is_empty() {
            let _ = write!(out, "<{name}>{}</{name}>", escaped(value));
        }
    };
    element("dc:title", info.title.as_deref().unwrap_or_default());
    element("dc:creator", &info.authors.join("; "));
    element("cp:keywords", &info.keywords.join("; "));
    element("dc:description", info.summary.as_deref().unwrap_or_default());
    let time = modified.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    for name in ["created", "modified"] {
        let _ = write!(out, "<dcterms:{name} xsi:type=\"dcterms:W3CDTF\">{time}</dcterms:{name}>");
    }
    out.push_str("</cp:coreProperties>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_are_always_valid() {
        assert_eq!(uri("https://a.b/中 文?q=[1]#x#y"), "https://a.b/%E4%B8%AD%20%E6%96%87?q=%5B1%5D#x%23y");
        assert_eq!(uri("a%20b%zz"), "a%20b%25zz");
    }

    #[test]
    fn relationship_ids_are_shared_per_target() {
        let mut r = Relations::default();
        assert_eq!(r.hyperlink("https://a"), "rId1");
        assert_eq!(r.image("media/image1.png"), "rId2");
        assert_eq!(r.hyperlink("https://a"), "rId1");
        let xml = relations(&r, "");
        assert_eq!(xml.matches("<Relationship ").count(), 2);
        assert!(xml.contains("Target=\"https://a\" TargetMode=\"External\""));
    }
}
