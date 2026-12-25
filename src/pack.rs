//! `mdpack pack`: a Markdown file and everything it refers to in one zip.
//!
//! ```text
//! note.zip
//! └── note/
//!     ├── note.md          (links rewritten)
//!     └── assets/
//!         └── image-2024….png
//! ```
//!
//! Only the bytes of link destinations change; the rest of the document, including
//! line endings and a byte order mark, is copied verbatim. Names inside the zip use
//! `/`, avoid what Windows forbids and stay unique on case-insensitive file systems.
//! Every entry keeps its file's modification time: the MS-DOS field in *local* time
//! (Windows Explorer, most tools) plus the UTC extended timestamp (Info-ZIP, 7-Zip,
//! macOS), which does not shift across time zones.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::{Timestamp, tz::TimeZone};
use zip::write::FullFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::assets::{AssetSet, Resolver, Target, link_escape, percent_decode, portable_name, same_bytes};
use crate::diag::{Diagnostics, LineCounter};
use crate::fsutil::{AtomicFile, canonical};
use crate::markdown::scan::{AssetRef, RefKind, Syntax, scan};
use crate::markdown::{front_matter, strip_bom};
use crate::{Error, Result};

const ASSET_DIR: &str = "assets";

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub input: PathBuf,
    /// Default: `<stem>.zip` next to the document. May name an existing folder.
    pub output: Option<PathBuf>,
    /// Remove the Markdown file and its images once the archive is verified.
    pub delete: bool,
    pub force: bool,
    /// Leave links to local files alone, pack only images and media.
    pub images_only: bool,
    /// Work out what would be packed, write nothing.
    pub dry_run: bool,
    /// Any unresolved reference is an error.
    pub strict: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub output: PathBuf,
    pub bytes: u64,
    pub media: usize,
    pub linked: usize,
    /// References that shared an already packed file.
    pub duplicates: usize,
    /// (file on disk, name in the archive)
    pub files: Vec<(PathBuf, String)>,
    pub deleted: Vec<PathBuf>,
    pub freed: u64,
    /// Why `--delete` kept the originals, or some of them.
    pub kept: Option<String>,
}

pub fn run(options: &Options, diag: &mut Diagnostics) -> Result<Summary> {
    let input = canonical(&options.input).map_err(|e| Error::at(&options.input, e))?;
    if input.is_dir() {
        return Err(Error::at(&options.input, "is a folder, not a Markdown file"));
    }
    let dir = input.parent().ok_or_else(|| Error::at(&input, "has no parent folder"))?;
    let utf8 = |s: Option<&std::ffi::OsStr>| {
        s.and_then(|s| s.to_str())
            .map(str::to_owned)
            .ok_or_else(|| Error::at(&input, "file name is not valid UTF-8"))
    };
    let (name, stem) = (utf8(input.file_name())?, utf8(input.file_stem())?);

    let output = match &options.output {
        None => dir.join(format!("{stem}.zip")),
        Some(o) if o.is_dir() => o.join(format!("{stem}.zip")),
        Some(o) => o.clone(),
    };
    if output.exists() && !options.force {
        return Err(Error::at(&output, "already exists (use --force to overwrite)"));
    }

    let mut file = File::open(&input).map_err(|e| Error::at(&input, e))?;
    let modified = file.metadata()?.modified().ok();
    let mut source = Vec::new();
    file.read_to_end(&mut source).map_err(|e| Error::at(&input, e))?;
    let source = String::from_utf8(source)
        .map_err(|_| Error::at(&input, "is not UTF-8; convert it first (e.g. from GBK) and try again"))?;

    let md_entry = portable_name(&name);
    let mut collector = Collector {
        dir,
        input: &input,
        renamed: (md_entry != name).then_some(md_entry.as_str()),
        images_only: options.images_only,
        resolver: Resolver::new(dir, root_url(strip_bom(&source)).as_deref()),
        assets: AssetSet::default(),
        unresolved: 0,
    };
    let text = collector.rewrite(&source, diag);
    let Collector { assets, unresolved, .. } = collector;

    if options.strict && unresolved > 0 {
        let s = if unresolved == 1 { "" } else { "s" };
        return Err(Error::failed(format!(
            "--strict: {unresolved} unresolved reference{s}, nothing was written"
        )));
    }
    if let Ok(out) = canonical(&output)
        && (out == input || assets.assets().iter().any(|a| a.sources.iter().any(|s| s.path == out)))
    {
        return Err(Error::at(&output, "would overwrite the document or a file it refers to"));
    }

    let is_media = |a: &&crate::assets::Asset| a.sources.iter().any(|s| s.media);
    let media = assets.assets().iter().filter(is_media).count();
    let mut summary = Summary {
        output,
        media,
        linked: assets.assets().len() - media,
        duplicates: assets.duplicates,
        files: assets
            .assets()
            .iter()
            .flat_map(|a| a.sources.iter().map(|s| (s.path.clone(), format!("{ASSET_DIR}/{}", a.name))))
            .collect(),
        ..Summary::default()
    };
    if options.dry_run {
        return Ok(summary);
    }

    let top = portable_name(&stem);
    let plan = Plan {
        top: &top,
        md_entry: &md_entry,
        text: &text,
        modified,
        assets: &assets,
        tz: &TimeZone::system(),
    };
    let (atomic, file) = AtomicFile::create(&summary.output, options.force)?;
    let file = plan.write(BufWriter::with_capacity(256 * 1024, file))?;
    let file = file.into_inner().map_err(|e| Error::at(&summary.output, e.error()))?;
    summary.bytes = file.metadata()?.len();
    atomic.commit(file)?;

    if options.delete {
        if unresolved > 0 {
            summary.kept = Some("some references could not be resolved, so the archive is incomplete".into());
        } else {
            delete_originals(&plan, &input, &source, &mut summary, diag);
        }
    }
    Ok(summary)
}

/// `typora-root-url` from the front matter.
fn root_url(text: &str) -> Option<String> {
    front_matter::split(text).and_then(|(yaml, _)| front_matter::parse(yaml).root_url)
}

// ---------------------------------------------------------------------------
// Rewriting
// ---------------------------------------------------------------------------

struct Collector<'a> {
    dir: &'a Path,
    input: &'a Path,
    /// New name of the document if it could not keep its own.
    renamed: Option<&'a str>,
    images_only: bool,
    resolver: Resolver,
    assets: AssetSet,
    unresolved: usize,
}

impl Collector<'_> {
    /// Returns the document with every resolvable reference pointed into the asset folder.
    fn rewrite(&mut self, source: &str, diag: &mut Diagnostics) -> String {
        let body = strip_bom(source);
        let mut lines = LineCounter::new(body);
        let mut out = String::with_capacity(source.len() + 256);
        out.push_str(&source[..source.len() - body.len()]);
        let mut last = 0;
        for r in scan(body) {
            let Range { start, end } = r.range;
            let line = lines.line_at(start);
            if let Some(new) = self.replacement(&r, &body[start..end], line, diag) {
                out.push_str(&body[last..start]);
                out.push_str(&new);
                last = end;
            }
        }
        out.push_str(&body[last..]);
        out
    }

    fn replacement(
        &mut self,
        r: &AssetRef<'_>,
        raw: &str,
        line: usize,
        diag: &mut Diagnostics,
    ) -> Option<String> {
        let link = r.kind == RefKind::Link;
        if link && self.images_only {
            return None;
        }
        let shown = abbreviate(raw);
        let mut unresolved = |message: String| {
            self.unresolved += 1;
            diag.warn(Some(line), message);
            None
        };
        match self.resolver.resolve(raw, &r.dest) {
            Target::Blank | Target::Remote | Target::Data | Target::Anchor(_) => None,
            // Prose in brackets that merely resembles a link.
            Target::Missing if link && r.syntax == Syntax::Lenient => None,
            Target::Missing => {
                let what = if link { "linked file" } else { "image" };
                unresolved(format!("{what} not found, link left unchanged: {shown}"))
            }
            Target::Directory(_) => {
                unresolved(format!("folders are not packed, link left unchanged: {shown}"))
            }
            Target::File { path, suffix } if path == self.input => {
                let here = self.renamed.map(link_escape);
                let bare = !raw.contains(['/', '\\']);
                match here {
                    None if bare => None,
                    None => Some(link_escape(&path.file_name()?.to_string_lossy()) + &suffix),
                    Some(name) => Some(name + &suffix),
                }
            }
            Target::File { path, suffix } => {
                let name = match self.assets.add(&path, !link) {
                    Ok(name) => name.to_owned(),
                    Err(e) => return unresolved(format!("cannot read {shown}: {e}")),
                };
                if link {
                    if is_markdown(&path) {
                        diag.warn(
                            Some(line),
                            format!("{shown} is packed as it is; files it refers to are not"),
                        );
                    }
                    if !path.starts_with(self.dir) {
                        diag.warn(
                            Some(line),
                            format!(
                                "linked file from outside the document's folder is packed: {}",
                                path.display()
                            ),
                        );
                    }
                }
                Some(format!("{ASSET_DIR}/{name}{suffix}"))
            }
        }
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| ["md", "markdown", "mdown", "mkd"].iter().any(|m| e.eq_ignore_ascii_case(m)))
}

fn abbreviate(s: &str) -> String {
    match s.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Archive
// ---------------------------------------------------------------------------

/// Everything that goes into the archive, so that writing and verifying agree.
struct Plan<'a> {
    /// Top-level folder inside the zip.
    top: &'a str,
    /// Markdown file name inside that folder.
    md_entry: &'a str,
    /// Rewritten Markdown.
    text: &'a str,
    /// Modification time of the original Markdown file.
    modified: Option<SystemTime>,
    assets: &'a AssetSet,
    /// Zone of the MS-DOS (local time) timestamps.
    tz: &'a TimeZone,
}

impl Plan<'_> {
    fn md_path(&self) -> String {
        format!("{}/{}", self.top, self.md_entry)
    }

    fn asset_path(&self, name: &str) -> String {
        format!("{}/{ASSET_DIR}/{name}", self.top)
    }

    fn write<W: Write + Seek>(&self, w: W) -> Result<W> {
        let mut zip = ZipWriter::new(w);
        let deflate = CompressionMethod::Deflated;
        zip.start_file(
            self.md_path(),
            entry_options(deflate, self.text.len() as u64, self.modified, self.tz),
        )?;
        zip.write_all(self.text.as_bytes())?;
        for a in self.assets.assets() {
            let path = &a.sources[0].path;
            let mut f = File::open(path).map_err(|e| Error::at(path, e))?;
            let meta = f.metadata().map_err(|e| Error::at(path, e))?;
            let method = if is_compressed(&a.name) { CompressionMethod::Stored } else { deflate };
            let options = entry_options(method, meta.len(), meta.modified().ok(), self.tz);
            zip.start_file(self.asset_path(&a.name), options)?;
            let copied = io::copy(&mut f, &mut zip).map_err(|e| Error::at(path, e))?;
            if copied != meta.len() {
                return Err(Error::at(path, "changed while it was being packed"));
            }
        }
        Ok(zip.finish()?)
    }

    /// Reads the archive back and compares every entry with every file it stands for.
    fn verify(&self, archive: &Path) -> Result<()> {
        let mut zip = ZipArchive::new(io::BufReader::new(File::open(archive)?))?;
        let mut check = |entry: String, source: &mut dyn Read| -> Result<()> {
            if same_bytes(zip.by_name(&entry)?, source)? {
                Ok(())
            } else {
                Err(Error::failed(format!("{entry} differs from its source")))
            }
        };
        check(self.md_path(), &mut self.text.as_bytes())?;
        for a in self.assets.assets() {
            for s in &a.sources {
                let mut f = File::open(&s.path).map_err(|e| Error::at(&s.path, e))?;
                check(self.asset_path(&a.name), &mut f)?;
            }
        }
        Ok(())
    }
}

/// Already-compressed formats are stored; deflating them only burns CPU.
fn is_compressed(name: &str) -> bool {
    #[rustfmt::skip]
    const COMPRESSED: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "jxl", "mp4", "m4v", "mov", "webm", "mkv", "mp3", "m4a",
        "ogg", "flac", "zip", "gz", "xz", "zst", "bz2", "7z", "rar", "docx", "xlsx", "pptx", "epub", "svgz",
    ];
    name.rsplit_once('.').is_some_and(|(_, ext)| COMPRESSED.contains(&ext))
}

/// Options for one entry, stamped with the source file's real modification time.
/// A part that cannot be represented (no time, or a date outside the format's
/// range) is left at the zip crate's default.
fn entry_options(
    method: CompressionMethod,
    size: u64,
    modified: Option<SystemTime>,
    tz: &TimeZone,
) -> FullFileOptions<'static, 'static> {
    // Deflate may grow incompressible data a little, hence the margin.
    let large = size > u64::from(u32::MAX) - (1 << 24);
    let mut options = FullFileOptions::default().compression_method(method).large_file(large);
    let Some(ts) = modified.and_then(|t| Timestamp::try_from(t).ok()) else { return options };
    if let Some(dos) = dos_time(tz.to_datetime(ts)) {
        options = options.last_modified_time(dos);
    }
    if let Ok(secs) = u32::try_from(ts.as_second()) {
        options = options.clone().with_extended_timestamp(Some(secs), None, None).unwrap_or(options);
    }
    options
}

/// MS-DOS timestamps cover 1980..=2107 only.
fn dos_time(dt: jiff::civil::DateTime) -> Option<zip::DateTime> {
    zip::DateTime::from_date_and_time(
        u16::try_from(dt.year()).ok()?,
        u8::try_from(dt.month()).ok()?,
        u8::try_from(dt.day()).ok()?,
        u8::try_from(dt.hour()).ok()?,
        u8::try_from(dt.minute()).ok()?,
        u8::try_from(dt.second()).ok()?,
    )
    .ok()
}

// ---------------------------------------------------------------------------
// --delete
// ---------------------------------------------------------------------------

/// Removes the document and its images, but only what is provably in the archive.
/// Files that are merely linked stay: they usually have a life of their own.
fn delete_originals(
    plan: &Plan<'_>,
    input: &Path,
    source: &str,
    summary: &mut Summary,
    diag: &mut Diagnostics,
) {
    let unchanged = || fs::read(input).is_ok_and(|now| now == source.as_bytes());
    if let Err(e) = plan.verify(&summary.output) {
        summary.kept = Some(format!("the archive could not be verified: {e}"));
        return;
    }
    if !unchanged() {
        summary.kept = Some("the document changed while it was being packed".into());
        return;
    }
    let neighbours = other_documents(input);
    let mut failed = 0;
    let mut remove = |path: &Path, diag: &mut Diagnostics| {
        let len = fs::metadata(path).map_or(0, |m| m.len());
        match fs::remove_file(path) {
            Ok(()) => {
                summary.freed += len;
                summary.deleted.push(path.to_owned());
            }
            Err(e) => {
                failed += 1;
                diag.warn(None, format!("could not delete {}: {e}", path.display()));
            }
        }
    };
    for s in plan.assets.assets().iter().flat_map(|a| &a.sources).filter(|s| s.media) {
        let name = s.path.file_name().unwrap_or_default().to_string_lossy();
        match neighbours.iter().find(|(_, text)| text.contains(&*name)) {
            Some((other, _)) => {
                let other = other.file_name().unwrap_or_default().to_string_lossy();
                diag.warn(None, format!("kept {}: {other} refers to it too", s.path.display()));
            }
            None => remove(&s.path, diag),
        }
    }
    remove(input, diag);
    if failed > 0 {
        summary.kept = Some(format!("{failed} file(s) could not be deleted"));
    }
}

/// The other Markdown files in the same folder, with a percent-decoded copy of the
/// text appended for searching.
fn other_documents(input: &Path) -> Vec<(PathBuf, String)> {
    let Some(entries) = input.parent().and_then(|d| fs::read_dir(d).ok()) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != input && is_markdown(p) && p.is_file())
        .filter_map(|p| {
            let mut text = String::from_utf8_lossy(&fs::read(&p).ok()?).into_owned();
            if let Some(decoded) = percent_decode(&text) {
                text.push('\n');
                text.push_str(&decoded);
            }
            Some((p, text))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_keep_real_modification_time() {
        // 12:34:57 UTC; the DOS field has 2-second resolution, so it reads :56.
        let ts: Timestamp = "2024-06-15T12:34:57Z".parse().unwrap();
        let tz = TimeZone::fixed(jiff::tz::offset(-8)); // 04:34 local
        let assets = AssetSet::default();
        let modified = SystemTime::try_from(ts).ok();
        let plan = Plan { top: "n", md_entry: "n.md", text: "hi", modified, assets: &assets, tz: &tz };
        let bytes = plan.write(io::Cursor::new(Vec::new())).unwrap();

        let mut zip = ZipArchive::new(bytes).unwrap();
        let f = zip.by_name("n/n.md").unwrap();
        let d = f.last_modified().expect("dos time");
        assert_eq!(
            (d.year(), d.month(), d.day(), d.hour(), d.minute(), d.second()),
            (2024, 6, 15, 4, 34, 56),
            "DOS time is local time"
        );
        let utc = f.extra_data_fields().find_map(|e| match e {
            zip::extra_fields::ExtraField::ExtendedTimestamp(x) => x.mod_time(),
            _ => None,
        });
        assert_eq!(utc, Some(ts.as_second() as u32), "UT field is UTC");
    }

    #[test]
    fn out_of_range_times_fall_back_without_failing() {
        let tz = TimeZone::UTC;
        // 1970: no DOS representation, but a valid UT value
        let _ = entry_options(CompressionMethod::Stored, 1, Some(SystemTime::UNIX_EPOCH), &tz);
        let _ = entry_options(CompressionMethod::Stored, u64::MAX, None, &tz);
        assert!(dos_time("1979-12-31T23:59:59".parse().unwrap()).is_none());
        assert!(dos_time("1980-01-01T00:00:00".parse().unwrap()).is_some());
    }
}
