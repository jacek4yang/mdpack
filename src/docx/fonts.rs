//! Editable, full-face OOXML embedding (ECMA-376, 17.8.1).
use crate::config::Fonts;
use crate::fonts::{alias, local};
use crate::{Error, Result};
use fontdb::{Database, Style};
use sha2::{Digest, Sha256};
use ttf_parser::{Face, Permissions, Tag};

#[derive(Debug)]
pub struct Embedded {
    pub family: String,
    pub style: &'static str,
    pub key: String,
    pub bytes: Vec<u8>,
}

const STYLES: [&str; 4] = ["Regular", "Bold", "Italic", "BoldItalic"];

pub fn resolve(cfg: &Fonts) -> Result<Vec<Embedded>> {
    if !cfg.embed {
        return Ok(Vec::new());
    }
    let mut db = Database::new();
    for data in local(cfg)? {
        db.load_font_data(data);
    }
    let families = [&cfg.latin, &cfg.body, &cfg.heading, &cfg.emphasis, &cfg.mono, &cfg.math];
    let matches = |f: &fontdb::FaceInfo, family: &str| {
        f.families.iter().any(|(n, _)| alias(n).eq_ignore_ascii_case(alias(family)))
    };
    // Do not mix unrelated releases of the same family. A complete local kit
    // also avoids an expensive scan of installed fonts.
    let supplied = |family: &str| db.faces().any(|f| matches(f, family));
    let mut system = Database::new();
    if !cfg.project_only && families.iter().any(|name| !supplied(name)) {
        system.load_system_fonts();
    }
    let mut output = Vec::new();
    let mut problems = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut total = 0usize;
    for family in families {
        if !seen.insert(family) {
            continue;
        }
        let mut slots = [None; 4];
        let db = if supplied(family) { &db } else { &system };
        for f in db.faces().filter(|f| matches(f, family)) {
            // Do not substitute a light/condensed sibling for a regular face.
            if f.stretch != fontdb::Stretch::Normal {
                continue;
            }
            let bold = match f.weight.0 {
                400 => 0,
                700 => 1,
                _ => continue,
            };
            let slot = bold + 2 * usize::from(f.style != Style::Normal);
            slots[slot].get_or_insert(f.id);
        }
        if slots[0].is_none() {
            problems.push(format!("{family}: missing regular face"));
            continue;
        }
        for (id, style) in slots.into_iter().zip(STYLES) {
            let Some(id) = id else { continue };
            let result = db
                .with_face_data(id, |bytes, index| editable(bytes, index))
                .unwrap_or(Err("could not read font"));
            match result {
                Err(reason) => problems.push(format!("{family} {style}: {reason}")),
                Ok(mut bytes) => {
                    total += bytes.len();
                    if total > 384 << 20 {
                        return Err(Error::failed("embedded fonts exceed 384 MiB"));
                    }
                    let key = obfuscate(&mut bytes);
                    output.push(Embedded { family: family.clone(), style, key, bytes });
                }
            }
        }
    }
    if !problems.is_empty() {
        return Err(Error::failed(format!(
            "DOCX font embedding failed: {}. Supply editable fonts via --font-dir or use --no-embed-fonts.",
            problems.join("; ")
        )));
    }
    Ok(output)
}

fn editable(data: &[u8], index: u32) -> std::result::Result<Vec<u8>, &'static str> {
    let face = Face::parse(data, index).map_err(|_| "invalid font")?;
    let raw = face.raw_face();
    let table = |t| raw.table(Tag::from_bytes(t));
    let flags = table(b"OS/2").and_then(|t| t.get(8..10)).ok_or("missing embedding permissions")?;
    if u16::from_be_bytes([flags[0], flags[1]]) & 0x0200 != 0 {
        return Err("bitmap-only embedding");
    }
    match face.permissions() {
        Some(Permissions::Editable | Permissions::Installable) => {}
        Some(Permissions::PreviewAndPrint) => return Err("preview/print only; not editable"),
        _ => return Err("restricted or invalid embedding permissions"),
    }
    if table(b"fvar").is_some() {
        return Err("use a static face instead of a variable font");
    }
    if table(b"glyf").is_none() && table(b"CFF ").is_none() {
        return Err("unsupported font outlines");
    }
    if !data.starts_with(b"ttcf") {
        return if (32..=96 << 20).contains(&data.len()) {
            Ok(data.to_vec())
        } else {
            Err("invalid font length")
        };
    }
    // A collection can contain unrelated faces with different permissions.
    // Relocate only this face's tables. Keep all glyphs, hinting and MATH.
    let n = raw.table_records.len();
    if !(1..4096).contains(&n) {
        return Err("invalid SFNT directory");
    }
    let mut out = Vec::with_capacity(12 + 16 * usize::from(n));
    out.extend_from_slice(if table(b"CFF ").is_some() { b"OTTO" } else { b"\x00\x01\x00\x00" });
    let power = n.ilog2() as u16;
    let range = 16u16 << power;
    for value in [n, range, power, n * 16 - range] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out.resize(12 + 16 * usize::from(n), 0);
    let mut head = None;
    for (i, record) in raw.table_records.into_iter().enumerate() {
        let src = raw.table(record.tag).ok_or("invalid SFNT table")?;
        let start = out.len();
        if start + src.len() > 96 << 20 {
            return Err("font exceeds 96 MiB");
        }
        out.extend_from_slice(src);
        out.resize(out.len().next_multiple_of(4), 0);
        if record.tag == Tag::from_bytes(b"head") {
            if src.len() < 12 {
                return Err("short head table");
            }
            out[start + 8..start + 12].fill(0);
            head = Some(start);
        }
        let values = [record.tag.0, checksum(&out[start..]), start as u32, src.len() as u32];
        for (j, v) in values.iter().enumerate() {
            let at = 12 + 16 * i + 4 * j;
            out[at..at + 4].copy_from_slice(&v.to_be_bytes());
        }
    }
    let at = head.ok_or("missing head table")? + 8;
    let adjustment = 0xb1b0_afba_u32.wrapping_sub(checksum(&out));
    out[at..at + 4].copy_from_slice(&adjustment.to_be_bytes());
    Ok(out)
}

fn checksum(aligned: &[u8]) -> u32 {
    aligned.chunks_exact(4).fold(0, |s, w| s.wrapping_add(u32::from_be_bytes([w[0], w[1], w[2], w[3]])))
}

/// Stable, content-derived GUID so reproducible exports stay byte-identical.
fn obfuscate(bytes: &mut [u8]) -> String {
    let mut id = Sha256::digest(&*bytes);
    id[6] = (id[6] & 15) | 0x80;
    id[8] = (id[8] & 63) | 0x80;
    let mut key = String::from("{");
    for (i, b) in id[..16].iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            key.push('-');
        }
        key.push_str(&format!("{b:02X}"));
    }
    key.push('}');
    for (i, b) in bytes[..32].iter_mut().enumerate() {
        *b ^= id[15 - i % 16];
    }
    key
}
