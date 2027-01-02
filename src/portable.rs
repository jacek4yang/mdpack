//! Reversible Word documents: a regular OOXML package with an explicitly
//! related custom XML source part. No macros, plugins or executable payloads.
mod inspect;
mod reconcile;
mod word;

pub use inspect::{Inspection, inspect};
pub use reconcile::{Finding, Level};

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::config::{Config, DEFAULT_TOML};
use crate::diag::Diagnostics;
use crate::docx::{self, SourceGroup};
use crate::fsutil::{AtomicFile, canonical};
use crate::markdown::strip_bom;
use crate::{Error, Result, pack};

const NS: &str = "https://github.com/jacek4yang/mdpack/portable/v1";
const PAYLOAD: &str = "customXml/item1.xml";
const PROPS: &str = "customXml/itemProps1.xml";
const PROPS_RELS: &str = "customXml/_rels/item1.xml.rels";
const RELS: &str = "word/_rels/document.xml.rels";
const TYPES: &str = "[Content_Types].xml";
const W: &str = "word/document.xml";
const CUSTOM_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
const PROP_TYPE: &str = "application/vnd.openxmlformats-officedocument.customXmlProperties+xml";
const LIMIT: u64 = 384 * 1024 * 1024;
const ENTRY_LIMIT: usize = 20_000;

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    markdown: String,
    archive_sha256: String,
    source_sha256: String,
    config: String,
    toc: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    link_targets: std::collections::BTreeMap<String, String>,
    groups: Vec<SourceGroup>,
    group_hashes: HashMap<usize, String>,
    unmarked: Vec<String>,
    body_hash: String,
    auxiliary_hash: String,
    /// The mdpack version that wrote the payload (absent before 1.2).
    #[serde(default)]
    generator: String,
    /// How `group_hashes` were computed: 1 before 1.2, when they hashed debug
    /// output of the block reader; see `word::FINGERPRINT`.
    #[serde(default = "first_fingerprint")]
    fingerprint: u32,
}

fn first_fingerprint() -> u32 {
    1
}

#[derive(Debug, Clone, Default)]
pub struct UnpackOptions {
    pub input: PathBuf,
    /// Newly created project directory. Existing directories are never overwritten.
    pub output: Option<PathBuf>,
    /// Recover the original packed project, ignoring later Word edits.
    pub original: bool,
    /// Write what can be recovered even where an edit cannot be carried into
    /// Markdown exactly, with a report (`mdpack-recovery.txt`).
    pub best_effort: bool,
    /// Rebuild Markdown from the Word content alone, ignoring any embedded source.
    /// Documents without embedded source are always rebuilt this way.
    pub reconstruct: bool,
}

/// How the Markdown was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// The embedded source, unchanged since it was written.
    Exact,
    /// The embedded source as it was packed, ignoring later Word edits (`--original`).
    Original,
    /// The embedded source with the Word edits carried into it.
    Reconciled,
    /// No usable source: Markdown rebuilt from the Word content (best effort).
    Reconstructed,
}

#[derive(Debug)]
pub struct UnpackSummary {
    pub output: PathBuf,
    pub markdown: PathBuf,
    pub recovery: Recovery,
    pub edited: bool,
    /// Source blocks kept byte for byte.
    pub reused: usize,
    /// Source blocks edited in place, keeping their Markdown syntax.
    pub patched: usize,
    /// Source blocks written again from the Word content.
    pub rewritten: usize,
    /// New blocks written from Word.
    pub inserted: usize,
    /// Source blocks deleted in Word.
    pub deleted: usize,
    /// Edited or added footnotes.
    pub notes: usize,
    /// Blocks of the edited document the recovered Markdown typesets back to, of all.
    pub verified: Option<(usize, usize)>,
    pub findings: Vec<Finding>,
    /// Bookmark matching only: the snapshot was written by another mdpack version.
    pub legacy: bool,
    /// The report written next to the Markdown, if any.
    pub report: Option<PathBuf>,
    /// For a reconstruction: what was found, and the pictures written.
    pub reconstructed: Option<(crate::wordread::Counts, usize)>,
}

fn err(message: impl Into<String>) -> Error {
    Error::failed(message)
}
pub(super) fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn checked_zip<R: Read + Seek>(r: R) -> Result<ZipArchive<R>> {
    let zip = ZipArchive::new(r)?;
    if zip.len() > ENTRY_LIMIT {
        return Err(err("package has too many entries"));
    }
    let mut total = 0u64;
    let mut names = HashSet::new();
    for i in 0..zip.len() {
        // ZipArchive metadata lookup does not decompress the entry.
        let name = zip.name_for_index(i).ok_or_else(|| err("invalid ZIP directory"))??;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(err(format!("duplicate package entry: {name}")));
        }
    }
    let mut zip = zip;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        total = total.checked_add(entry.size()).ok_or_else(|| err("package size overflow"))?;
        if total > LIMIT * 3 {
            return Err(err("package expanded size exceeds limit"));
        }
    }
    Ok(zip)
}

fn read_entry<R: Read + Seek>(zip: &mut ZipArchive<R>, path: &str, limit: u64) -> Result<Vec<u8>> {
    let mut f = zip.by_name(path)?;
    if f.size() > limit {
        return Err(err(format!("package entry too large: {path}")));
    }
    let mut out = Vec::with_capacity(f.size() as usize);
    (&mut f).take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(err("package entry exceeds limit"));
    }
    Ok(out)
}
fn read_text<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str, limit: u64) -> Result<String> {
    String::from_utf8(read_entry(zip, name, limit)?).map_err(|_| err(format!("{name} is not UTF-8 XML")))
}

fn safe_path(name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.starts_with('/') || name.contains(['\\', ':', '\0']) {
        return Err(err(format!("unsafe archive path: {name}")));
    }
    let mut result = PathBuf::new();
    for c in name.trim_end_matches('/').split('/') {
        if c.is_empty() || c == "." || c == ".." || c.ends_with(['.', ' ']) {
            return Err(err(format!("unsafe archive path: {name}")));
        }
        let stem = c.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(err(format!("unsafe reserved device name: {name}")));
        }
        result.push(c);
    }
    Ok(result)
}

fn unpack_archive(bytes: &[u8], root: &Path) -> Result<PathBuf> {
    let mut z = checked_zip(Cursor::new(bytes))?;
    let mut top = None::<PathBuf>;
    let mut total = 0u64;
    for i in 0..z.len() {
        let mut file = z.by_index(i)?;
        let rel = safe_path(&file.name()?)?;
        let first =
            PathBuf::from(rel.components().next().ok_or_else(|| err("empty archive path"))?.as_os_str());
        if top.as_ref().is_some_and(|t| *t != first) {
            return Err(err("archive must have a single project folder"));
        }
        top.get_or_insert(first);
        if file.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            return Err(err("symbolic links are not allowed in a portable source archive"));
        }
        total = total.checked_add(file.size()).ok_or_else(|| err("source size overflow"))?;
        if total > LIMIT {
            return Err(err("source archive exceeds expanded size limit"));
        }
        let dest = root.join(rel);
        if file.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        fs::create_dir_all(dest.parent().ok_or_else(|| err("invalid destination"))?)?;
        // Declared sizes can lie: bound the actual stream as well.
        let declared = file.size();
        let written = crate::ooxml::copy_new_file(&mut file, &dest, LIMIT - (total - declared))?;
        if written != declared {
            return Err(err("source archive entry size mismatch"));
        }
    }
    let p = root.join(top.ok_or_else(|| err("empty source archive"))?);
    if !p.is_dir() {
        return Err(err("source archive has no project directory"));
    }
    Ok(p)
}

fn markdown_in(project: &Path) -> Result<PathBuf> {
    let mut files = Vec::new();
    for item in fs::read_dir(project)? {
        let p = item?.path();
        if p.is_file()
            && p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        {
            files.push(p);
        }
    }
    if files.len() != 1 {
        return Err(err("portable project must contain exactly one root Markdown file"));
    }
    Ok(files.remove(0))
}

pub fn create(options: &docx::Options, diag: &mut Diagnostics) -> Result<docx::Summary> {
    let input = canonical(&options.input).map_err(|e| Error::at(&options.input, e))?;
    let output = options.output.clone().unwrap_or_else(|| input.with_extension("docx"));
    if output.exists() && canonical(&output).is_ok_and(|p| p == input) {
        return Err(Error::at(&output, "is the input file"));
    }
    let config_path =
        options.config.clone().or_else(|| Config::discover(input.parent().unwrap_or(Path::new("."))));
    let config = match &config_path {
        Some(path) => fs::read_to_string(path).map_err(|e| Error::at(path, e))?,
        None => DEFAULT_TOML.to_owned(),
    };
    let mut cfg = config_path.as_deref().map(Config::load).transpose()?.unwrap_or_default();
    options.configure(&mut cfg);
    let temp = tempfile::tempdir()?;
    let archive_path = temp.path().join("source.zip");
    // Use the same collector as the standalone pack command. Strict local
    // references make the embedded snapshot a self-contained project.
    let packed = pack::run(
        &pack::Options {
            input: input.clone(),
            output: Some(archive_path.clone()),
            strict: true,
            ..Default::default()
        },
        diag,
    )?;
    if fs::metadata(&archive_path)?.len() > LIMIT {
        return Err(err("packed source exceeds size limit"));
    }
    let archive = fs::read(&archive_path)?;
    let project = unpack_archive(&archive, &temp.path().join("unpacked"))?;
    let md = markdown_in(&project)?;
    let source = fs::read_to_string(&md)?;
    let source_no_bom = strip_bom(&source);
    let bom = source.len() - source_no_bom.len();
    let mut groups = Vec::new();
    let mut notes = Vec::new();
    let mut links = docx::LinkBase::for_output(&output)?;
    links.originals.insert(canonical(&md)?, input.clone());
    for (original, name) in packed.files {
        links.originals.entry(canonical(&project.join(name))?).or_insert(original);
    }
    let extras = docx::Extras { links, ..Default::default() };
    let (doc, pictures) = docx::convert_mapped(
        source_no_bom,
        &project,
        cfg,
        fs::metadata(&input)?.modified().ok(),
        Cursor::new(Vec::new()),
        diag,
        &mut groups,
        &mut notes,
        &extras,
    )?;
    for group in &mut groups {
        group.start += bom;
    }
    if options.strict && !diag.is_empty() {
        return Err(err("--strict: warnings; nothing written"));
    }
    let mut zip = checked_zip(Cursor::new(doc.into_inner()))?;
    let inspected = word::inspect(&mut zip)?;
    let manifest = Manifest {
        version: 1,
        markdown: md.file_name().unwrap().to_string_lossy().into_owned(),
        archive_sha256: digest(&archive),
        source_sha256: digest(source.as_bytes()),
        config,
        toc: options.toc,
        link_targets: extras.links.targets.into_inner(),
        groups,
        group_hashes: inspected.group_hashes,
        unmarked: inspected.unmarked,
        body_hash: inspected.body_hash,
        auxiliary_hash: inspected.auxiliary_hash,
        generator: concat!("mdpack ", env!("CARGO_PKG_VERSION")).to_owned(),
        fingerprint: word::FINGERPRINT,
    };
    // XML only, with two bounded base64 fields. A real custom XML package part
    // is used rather than an unreferenced file trailing a DOCX zip.
    let meta = serde_json::to_vec(&manifest).map_err(|e| err(e.to_string()))?;
    let payload = format!(
        "<mdpack xmlns=\"{NS}\" version=\"1\"><manifest>{}</manifest><archive>{}</archive></mdpack>",
        STANDARD.encode(meta),
        STANDARD.encode(archive)
    );
    let rels = read_text(&mut zip, RELS, 8 * 1024 * 1024)?;
    let types = read_text(&mut zip, TYPES, 8 * 1024 * 1024)?;
    let rels = insert_before(
        &rels,
        "</Relationships>",
        &format!("<Relationship Id=\"rIdMdpackSource\" Type=\"{CUSTOM_REL}\" Target=\"../{PAYLOAD}\"/>"),
    )?;
    let types = insert_before(
        &types,
        "</Types>",
        &format!("<Override PartName=\"/{PROPS}\" ContentType=\"{PROP_TYPE}\"/>"),
    )?;
    let props = "<ds:datastoreItem ds:itemID=\"{B3550B84-7465-4C4A-B163-D9965236D9D0}\" xmlns:ds=\"http://schemas.openxmlformats.org/officeDocument/2006/customXml\"><ds:schemaRefs/></ds:datastoreItem>";
    let props_rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps\" Target=\"itemProps1.xml\"/></Relationships>";
    let replacement =
        HashMap::from([(RELS.to_owned(), rels.into_bytes()), (TYPES.to_owned(), types.into_bytes())]);
    let extra =
        [(PAYLOAD, payload.as_bytes()), (PROPS, props.as_bytes()), (PROPS_RELS, props_rels.as_bytes())];
    let bytes = rewrite_zip(&mut zip, &output, options.force, replacement, &HashSet::new(), &extra)?;
    Ok(docx::Summary { output, bytes, pictures, config: config_path })
}

fn insert_before(xml: &str, end: &str, insert: &str) -> Result<String> {
    let at = xml.rfind(end).ok_or_else(|| err("cannot update package XML"))?;
    let mut out = String::with_capacity(xml.len() + insert.len());
    out.push_str(&xml[..at]);
    out.push_str(insert);
    out.push_str(&xml[at..]);
    Ok(out)
}

fn rewrite_zip<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    output: &Path,
    force: bool,
    mut replacement: HashMap<String, Vec<u8>>,
    remove: &HashSet<String>,
    extra: &[(&str, &[u8])],
) -> Result<u64> {
    let (atomic, file) = AtomicFile::create(output, force)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        let name = f.name()?.into_owned();
        if remove.contains(&name) {
            continue;
        }
        if let Some(bytes) = replacement.remove(&name) {
            writer.start_file(name, options)?;
            writer.write_all(&bytes)?;
        } else {
            writer.raw_copy_file(f)?;
        }
    }
    if !replacement.is_empty() {
        return Err(err("missing part to rewrite"));
    }
    for (name, bytes) in extra {
        writer.start_file(*name, options)?;
        writer.write_all(bytes)?;
    }
    let file = writer.finish()?;
    let bytes = file.metadata()?.len();
    atomic.commit(file)?;
    Ok(bytes)
}

fn payload<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<(String, Manifest, Vec<u8>)> {
    find_payload(zip)?.ok_or_else(|| {
        err("no mdpack source part found; this may be an ordinary DOCX or the editor removed its custom XML")
    })
}

fn find_payload<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<Option<(String, Manifest, Vec<u8>)>> {
    // Word is free to renumber customXml/itemN.xml, so locate by namespace.
    let names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.name_for_index(i).and_then(|r| r.ok()))
        .filter(|n| n.starts_with("customXml/") && n.ends_with(".xml") && !n.contains("/_rels/"))
        .map(|n| n.into_owned())
        .collect();
    let mut found = None;
    for name in names {
        let raw = read_text(zip, &name, LIMIT * 2)?;
        let Ok(doc) = roxmltree::Document::parse(&raw) else {
            continue;
        };
        let root = doc.root_element();
        if !root.has_tag_name((NS, "mdpack")) {
            continue;
        }
        if found.is_some() {
            return Err(err("multiple mdpack source parts; refusing ambiguous restoration"));
        }
        let parse = |tag| -> Result<Vec<u8>> {
            let text = root
                .children()
                .find(|n| n.has_tag_name((NS, tag)))
                .and_then(|n| n.text())
                .ok_or_else(|| err(format!("missing portable {tag}")))?;
            let data: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            STANDARD.decode(data).map_err(|_| err(format!("invalid portable {tag} encoding")))
        };
        let manifest: Manifest =
            serde_json::from_slice(&parse("manifest")?).map_err(|e| err(format!("manifest: {e}")))?;
        let archive = parse("archive")?;
        if manifest.version != 1
            || archive.len() as u64 > LIMIT
            || digest(&archive) != manifest.archive_sha256
        {
            return Err(err("portable payload version or archive digest mismatch"));
        }
        found = Some((name, manifest, archive));
    }
    Ok(found)
}

pub fn unpack(options: &UnpackOptions) -> Result<UnpackSummary> {
    let input = canonical(&options.input)?;
    let default = input.with_extension("").with_file_name(format!(
        "{}-markdown",
        input.file_stem().and_then(|s| s.to_str()).unwrap_or("document")
    ));
    let output = options.output.clone().unwrap_or(default);
    if output.symlink_metadata().is_ok() {
        return Err(Error::at(&output, "output directory already exists"));
    }
    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let temp = tempfile::tempdir_in(parent)?;
    let mut zip = checked_zip(File::open(&input)?)?;
    let found = if options.reconstruct { None } else { find_payload(&mut zip)? };
    let Some((_, manifest, archive)) = found else {
        if options.original {
            return Err(err("no mdpack source part found, so there is no original to restore"));
        }
        drop(zip);
        return reconstruct(&input, &output, temp);
    };
    let project = unpack_archive(&archive, temp.path())?;
    let safe = safe_path(&manifest.markdown)?;
    if safe.components().count() != 1 {
        return Err(err("invalid root Markdown filename"));
    }
    let md_path = project.join(&safe);
    let source = fs::read_to_string(&md_path)?;
    if digest(source.as_bytes()) != manifest.source_sha256 {
        return Err(err("Markdown digest mismatch"));
    }
    let edited = match word::inspect(&mut zip) {
        Ok(current) => {
            current.body_hash != manifest.body_hash || current.auxiliary_hash != manifest.auxiliary_hash
        }
        // Bookmarks an editor left unbalanced: certainly edited.
        Err(_) => true,
    };
    let mut summary = UnpackSummary {
        output: PathBuf::new(),
        markdown: PathBuf::new(),
        recovery: match (edited, options.original) {
            (false, _) => Recovery::Exact,
            (true, true) => Recovery::Original,
            (true, false) => Recovery::Reconciled,
        },
        edited,
        reused: manifest.groups.iter().filter(|g| g.visible).count(),
        patched: 0,
        rewritten: 0,
        inserted: 0,
        deleted: 0,
        notes: 0,
        verified: None,
        findings: Vec::new(),
        legacy: false,
        report: None,
        reconstructed: None,
    };
    if edited && !options.original {
        let settings = reconcile::Settings { best_effort: options.best_effort };
        match reconcile::reconcile(&mut zip, &input, &manifest, &source, &project, &settings)? {
            Some(r) => {
                summary.reused = r.reused;
                summary.patched = r.patched;
                summary.rewritten = r.rewritten;
                summary.inserted = r.inserted;
                summary.deleted = r.deleted;
                summary.notes = r.notes;
                summary.verified = Some(r.verified);
                summary.findings = r.findings;
                fs::write(&md_path, r.markdown)?;
            }
            None => {
                let changes = word::reconcile(&mut zip, &manifest, &source, &project)?;
                summary.rewritten = changes.rewritten;
                summary.reused = changes.reused;
                summary.legacy = true;
                fs::write(&md_path, changes.markdown)?;
            }
        }
        if summary.findings.iter().any(|f| f.level > Level::Info)
            || options.best_effort && !summary.findings.is_empty()
        {
            let mut report = String::from("mdpack recovery report\n\n");
            report.push_str(&format!("source: {}\n", input.display()));
            if let Some((same, all)) = summary.verified {
                report.push_str(&format!("{same} of {all} Word blocks typeset back identically\n"));
            }
            report.push('\n');
            for f in &summary.findings {
                report.push_str(&format!("{:?}: {}\n", f.level, f.message));
            }
            let path = project.join("mdpack-recovery.txt");
            fs::write(&path, report)?;
            summary.report = Some(path);
        }
    }
    fs::write(project.join("mdpack.toml"), &manifest.config)?;
    if manifest.toc {
        fs::write(project.join("mdpack-render-options.txt"), "mdpack docx --portable --toc <FILE.md>\n")?;
    }
    // Publish only after all extraction and conversion has succeeded.
    if output.symlink_metadata().is_ok() {
        return Err(Error::at(&output, "output directory appeared during extraction"));
    }
    fs::rename(&project, &output).map_err(|e| Error::at(&output, e))?;
    summary.report = summary.report.map(|p| output.join(p.file_name().unwrap()));
    summary.markdown = output.join(safe);
    summary.output = output;
    Ok(summary)
}

/// Markdown from the Word content alone, for documents mdpack did not write or
/// whose embedded source is gone.
fn reconstruct(input: &Path, output: &Path, temp: tempfile::TempDir) -> Result<UnpackSummary> {
    use crate::wordread::{ImportOptions, Severity, import};
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("document");
    let project = temp.path().join("project");
    let mut pkg = crate::ooxml::Package::open(File::open(input)?)?;
    let r = import(&mut pkg, &project, stem, &ImportOptions::default())?;
    let findings: Vec<Finding> = r
        .issues
        .iter()
        .map(|i| Finding {
            level: match i.severity {
                Severity::Info => Level::Info,
                Severity::Approximate => Level::Approximate,
                Severity::Lossy => Level::Lossy,
            },
            message: match &i.location {
                Some(at) => format!("{} ({at})", i.message),
                None => i.message.clone(),
            },
        })
        .collect();
    let mut report = String::from("mdpack reconstruction report\n\n");
    report.push_str(&format!("source: {}\n", input.display()));
    report.push_str(
        "This document carries no mdpack source, so the Markdown was rebuilt from the Word \
         content. It is a best-effort reconstruction, not an exact recovery.\n\n",
    );
    for f in &findings {
        report.push_str(&format!("{:?}: {}\n", f.level, f.message));
    }
    let report_path = project.join("mdpack-recovery.txt");
    let write_report = findings.iter().any(|f| f.level > Level::Info);
    if write_report {
        fs::write(&report_path, report)?;
    }
    let name = r.markdown.file_name().map(PathBuf::from).unwrap_or_default();
    if output.symlink_metadata().is_ok() {
        return Err(Error::at(output, "output directory appeared during extraction"));
    }
    fs::rename(&project, output).map_err(|e| Error::at(output, e))?;
    let c = &r.counts;
    let blocks = c.headings + c.paragraphs + c.lists + c.tables + c.images + c.equations + c.code_blocks;
    Ok(UnpackSummary {
        markdown: output.join(name),
        output: output.to_owned(),
        recovery: Recovery::Reconstructed,
        edited: true,
        reused: 0,
        patched: 0,
        rewritten: 0,
        inserted: blocks,
        deleted: 0,
        notes: c.footnotes,
        verified: None,
        findings,
        legacy: false,
        report: write_report.then(|| output.join("mdpack-recovery.txt")),
        reconstructed: Some((r.counts.clone(), r.assets)),
    })
}

fn remove_ranges(xml: &str, mut ranges: Vec<std::ops::Range<usize>>) -> String {
    ranges.sort_by_key(|r| r.start);
    let mut at = 0;
    let mut out = String::new();
    for r in ranges {
        if r.start >= at {
            out.push_str(&xml[at..r.start]);
            at = r.end;
        }
    }
    out.push_str(&xml[at..]);
    out
}

/// Strip the private source part and its relationships/bookmarks, retaining
/// all ordinary Word content and unrelated custom XML parts.
pub fn strip(input: &Path, output: &Path, force: bool) -> Result<()> {
    if output.exists() && canonical(input)? == canonical(output)? {
        return Err(Error::at(output, "strip requires a different output file"));
    }
    let mut zip = checked_zip(File::open(input)?)?;
    let (part, _, _) = payload(&mut zip)?;
    let rel_path = Path::new(&part);
    let rel_name = format!(
        "{}/_rels/{}.rels",
        rel_path.parent().unwrap().to_string_lossy(),
        rel_path.file_name().unwrap().to_string_lossy()
    )
    .replace('\\', "/");
    let mut removed = HashSet::from([part.clone(), rel_name.clone()]);
    if zip.index_for_name(&rel_name).is_some() {
        let xml = read_text(&mut zip, &rel_name, 8 * 1024 * 1024)?;
        let d = roxmltree::Document::parse(&xml).map_err(|e| err(e.to_string()))?;
        for n in d.root_element().children().filter(|n| n.is_element()) {
            if n.attribute("Type").is_some_and(|t| t.ends_with("/customXmlProps"))
                && let Some(target) = n.attribute("Target")
            {
                let p = word::resolve_part(&part, target)?;
                removed.insert(p);
            }
        }
    }
    let rel = read_text(&mut zip, RELS, 8 * 1024 * 1024)?;
    let d = roxmltree::Document::parse(&rel).map_err(|e| err(e.to_string()))?;
    let ranges = d
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.attribute("Type") == Some(CUSTOM_REL))
        .filter(|n| {
            n.attribute("Target").and_then(|t| word::resolve_part(W, t).ok()).as_deref()
                == Some(part.as_str())
        })
        .map(|n| n.range())
        .collect();
    let rel = remove_ranges(&rel, ranges);
    let types = read_text(&mut zip, TYPES, 8 * 1024 * 1024)?;
    let d = roxmltree::Document::parse(&types).map_err(|e| err(e.to_string()))?;
    let ranges = d
        .root_element()
        .children()
        .filter(|n| n.is_element())
        .filter(|n| {
            n.attribute("PartName").and_then(|p| p.strip_prefix('/')).is_some_and(|p| removed.contains(p))
        })
        .map(|n| n.range())
        .collect();
    let types = remove_ranges(&types, ranges);
    let doc = read_text(&mut zip, W, LIMIT)?;
    let cleaned = word::remove_bookmarks(&doc)?;
    let replacements = HashMap::from([
        (RELS.to_owned(), rel.into_bytes()),
        (TYPES.to_owned(), types.into_bytes()),
        (W.to_owned(), cleaned.into_bytes()),
    ]);
    rewrite_zip(&mut zip, output, force, replacements, &removed, &[])?;
    Ok(())
}
