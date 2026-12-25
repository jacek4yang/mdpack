//! From a destination in the document to a file on disk, and from there to a
//! portable, collision-free name in the archive.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::fsutil::canonical;

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Blank,
    /// Any URL with a scheme other than `file:`, including `mailto:`.
    Remote,
    Data,
    /// `#fragment` in the same document.
    Anchor(String),
    /// `suffix` is a trailing `?query`/`#fragment`, if any.
    File {
        path: PathBuf,
        suffix: String,
    },
    Directory(PathBuf),
    Missing,
}

#[derive(Debug, Clone)]
pub struct Resolver {
    dir: PathBuf,
    home: Option<PathBuf>,
    /// Typora's `typora-root-url`: base of paths starting with `/`.
    root: Option<PathBuf>,
    /// Files of the enclosing Obsidian vault by lower-cased name, read on demand.
    vault: OnceLock<HashMap<String, PathBuf>>,
}

/// Upper bound on directory entries visited while indexing a vault.
const MAX_VAULT_ENTRIES: usize = 200_000;

impl Resolver {
    /// `md_dir` is the canonical folder of the document.
    pub fn new(md_dir: &Path, root_url: Option<&str>) -> Self {
        let vars = if cfg!(windows) { ["USERPROFILE", "HOME"] } else { ["HOME", "USERPROFILE"] };
        let home = vars.iter().find_map(std::env::var_os).filter(|h| !h.is_empty()).map(PathBuf::from);
        Self::with_home(md_dir, root_url, home)
    }

    pub fn with_home(md_dir: &Path, root_url: Option<&str>, home: Option<PathBuf>) -> Self {
        let mut r = Self { dir: md_dir.to_owned(), home, root: None, vault: OnceLock::new() };
        r.root = root_url
            .map(str::trim)
            .filter(|u| !u.is_empty() && (!u.contains("://") || is_file_url(u)))
            .map(|u| r.expand(file_url_path(u).unwrap_or(u)));
        r
    }

    /// `raw` is the destination as written, `decoded` with escapes resolved.
    ///
    /// The literal text is tried before any decoding, because a file may really be
    /// called `100%25.png` or `a#b.png`.
    pub fn resolve(&self, raw: &str, decoded: &str) -> Target {
        let (raw, decoded) = (raw.trim(), decoded.trim());
        if raw.is_empty() {
            return Target::Blank;
        }
        if let Some(fragment) = decoded.strip_prefix('#') {
            let literal = self.dir.join(decoded);
            if !literal.is_file() {
                return Target::Anchor(percent_decode(fragment).unwrap_or_else(|| fragment.to_owned()));
            }
        }
        if starts_with_ignore_case(raw, "data:") {
            return Target::Data;
        }
        let file_url = is_file_url(raw);
        if !file_url && (raw.starts_with("//") || raw.contains("://") && scheme(raw).is_some()) {
            return Target::Remote;
        }
        let raw = file_url_path(raw).unwrap_or(raw);
        let decoded = file_url_path(decoded).unwrap_or(decoded);

        let mut directory = None;
        let mut splits = vec![raw.len()];
        splits.extend(raw.find(['?', '#']));
        splits.extend(raw.rfind('#'));
        splits.dedup();
        for at in splits {
            let suffix = &raw[at..];
            let head = &raw[..at];
            // The escapes that differ between the two never produce a bare suffix.
            let decoded_head = decoded.strip_suffix(suffix).unwrap_or(head);
            if head.is_empty() {
                continue;
            }
            for variant in variants(head, decoded_head) {
                for candidate in self.candidates(&variant) {
                    match canonical(&candidate) {
                        Ok(path) if path.is_file() => {
                            return Target::File { path, suffix: suffix.to_owned() };
                        }
                        Ok(path) if path.is_dir() => directory = directory.or(Some(path)),
                        _ => {}
                    }
                }
            }
        }
        if let Some(d) = directory {
            return Target::Directory(d);
        }
        if !file_url && scheme(raw).is_some() {
            return Target::Remote; // `mailto:`, `tel:`, `zotero:` …
        }
        self.find_in_vault(raw, decoded).unwrap_or(Target::Missing)
    }

    /// Paths a spelling may stand for, best guess first.
    fn candidates(&self, p: &str) -> impl Iterator<Item = PathBuf> {
        let rooted = p.strip_prefix('/').zip(self.root.as_ref()).map(|(rest, root)| root.join(rest));
        rooted.into_iter().chain(std::iter::once(self.expand(p)))
    }

    fn expand(&self, p: &str) -> PathBuf {
        if let (Some(rest), Some(home)) = (p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")), &self.home)
        {
            return home.join(rest);
        }
        self.dir.join(p) // an absolute `p` replaces `dir`
    }

    /// Obsidian links by file name alone, wherever the file lives in the vault.
    fn find_in_vault(&self, raw: &str, decoded: &str) -> Option<Target> {
        let at = raw.find('#').unwrap_or(raw.len());
        let (head, suffix) = raw.split_at(at);
        let index = self.vault.get_or_init(|| {
            self.dir.ancestors().find(|d| d.join(".obsidian").is_dir()).map(index_folder).unwrap_or_default()
        });
        if index.is_empty() {
            return None;
        }
        variants(head, decoded.strip_suffix(suffix).unwrap_or(head)).iter().find_map(|v| {
            let wanted = v.trim_start_matches(['/', '.']).to_lowercase();
            let name = wanted.rsplit('/').next()?;
            let path = index.get(name)?;
            // `sub/x.png` must agree with the folder too.
            let full = path.to_string_lossy().replace('\\', "/").to_lowercase();
            (full.ends_with(&format!("/{wanted}")))
                .then(|| Target::File { path: path.clone(), suffix: suffix.to_owned() })
        })
    }
}

/// Files below `root` by lower-cased name; the one closest to the root wins.
fn index_folder(root: &Path) -> HashMap<String, PathBuf> {
    let mut index = HashMap::new();
    let mut level = vec![root.to_owned()];
    let mut budget = MAX_VAULT_ENTRIES;
    while !level.is_empty() {
        let mut next = Vec::new();
        for dir in level {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(fs::DirEntry::file_name);
            for e in entries {
                budget = budget.saturating_sub(1);
                if budget == 0 {
                    return index;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                match e.file_type() {
                    Ok(t) if t.is_dir() && !name.starts_with('.') => next.push(e.path()),
                    Ok(t) if t.is_file() => {
                        index.entry(name.to_lowercase()).or_insert_with(|| e.path());
                    }
                    _ => {}
                }
            }
        }
        level = next;
    }
    index
}

/// Spellings to try: literal, unescaped, percent-decoded, and with `\` as `/` for
/// notes written on Windows. (Windows itself accepts both separators.)
fn variants(raw: &str, decoded: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(4);
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    add(raw.to_owned());
    add(decoded.to_owned());
    for s in [raw, decoded] {
        if let Some(d) = percent_decode(s) {
            add(d);
        }
    }
    if !cfg!(windows) {
        let slashed: Vec<String> =
            out.iter().filter(|v| v.contains('\\')).map(|v| v.replace('\\', "/")).collect();
        out.extend(slashed);
    }
    out
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn is_file_url(s: &str) -> bool {
    starts_with_ignore_case(s, "file:")
}

/// The path in `file:///abs`, `file:/abs`, `file://localhost/abs`,
/// `file:///C:/dir` or `file://server/share`.
fn file_url_path(url: &str) -> Option<&str> {
    if !is_file_url(url) {
        return None;
    }
    let rest = &url[5..];
    let path = match rest.strip_prefix("//") {
        Some(r) if starts_with_ignore_case(r, "localhost/") => &r[9..],
        Some(r) if r.starts_with('/') => r,
        Some(r) if r.as_bytes().get(1) == Some(&b':') => r, // file://C:/dir
        Some(_) => rest,                                    // //server/share
        None => rest,
    };
    // /C:/dir -> C:/dir
    let b = path.as_bytes();
    let drive = b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':';
    Some(if drive { &path[1..] } else { path })
}

/// URL scheme of at least two characters, so that `C:` stays a drive.
fn scheme(s: &str) -> Option<&str> {
    let (name, _) = s.split_once(':')?;
    let ok = name.len() >= 2
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    ok.then_some(name)
}

/// `None` if there is nothing to decode or the result is not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return None;
    }
    String::from_utf8(percent_decode_bytes(s)).ok()
}

pub(crate) fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: &u8| (*c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).and_then(hex), b.get(i + 2).and_then(hex))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Percent-encode the characters that end or confuse a Markdown link destination.
pub fn link_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_whitespace() || c.is_control() || "%()<>[]\\\"'#?`*".contains(c) {
            for b in c.to_string().bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// `CON`, `NUL`, `COM1` … cannot be file names on Windows, with or without an extension.
fn is_reserved_windows_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let b = base.as_bytes();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (b.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && (b'1'..=b'9').contains(&b[3]))
}

/// A single path component that is valid on Windows, macOS and Linux. Unlike
/// [`unique_name`] it keeps spaces and punctuation: it is for the folder and
/// Markdown file names the user will see.
pub fn portable_name(s: &str) -> String {
    let mut out: String =
        s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    out.truncate(out.trim_end_matches(['.', ' ']).len());
    if out.is_empty() {
        out = "note".into();
    }
    if is_reserved_windows_name(&out) {
        out.insert(0, '_');
    }
    out
}

/// Name for an asset inside the archive: safe on every OS, safe unescaped inside a
/// Markdown link, and unique even on case-insensitive file systems.
fn unique_name(src: &Path, used: &mut HashSet<String>) -> String {
    // ASCII: letters, digits, `-`, `_` only. Non-ASCII is kept as is (so combining
    // marks in macOS' decomposed file names survive) except whitespace/control.
    let clean = |s: &str, max: usize| -> String {
        s.chars()
            .map(|c| {
                let keep = if c.is_ascii() {
                    c.is_ascii_alphanumeric() || c == '-' || c == '_'
                } else {
                    !(c.is_whitespace() || c.is_control())
                };
                if keep { c } else { '_' }
            })
            .take(max)
            .collect()
    };
    // Even with four bytes per character this stays below the usual limit of 255 bytes.
    let mut stem = clean(&src.file_stem().unwrap_or_default().to_string_lossy(), 56);
    if stem.is_empty() {
        stem = "image".into();
    }
    if is_reserved_windows_name(&stem) {
        stem.insert(0, '_');
    }
    let ext = src.extension().map(|e| clean(&e.to_string_lossy(), 16).to_ascii_lowercase());
    let ext = ext.filter(|e| !e.is_empty()).map(|e| format!(".{e}")).unwrap_or_default();

    let mut name = format!("{stem}{ext}");
    let mut n = 1usize;
    while !used.insert(name.to_lowercase()) {
        n += 1;
        name = format!("{stem}-{n}{ext}");
    }
    name
}

// ---------------------------------------------------------------------------
// Assets of one document
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Asset {
    /// File name inside the asset folder.
    pub name: String,
    pub len: u64,
    /// Every file on disk with this content; the first one is packed.
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    /// Shown as an image or played, rather than merely linked.
    pub media: bool,
}

/// Files referenced by a document, each stored once however it is referenced.
#[derive(Debug, Default)]
pub struct AssetSet {
    assets: Vec<Asset>,
    /// Canonical path to (asset, source).
    by_path: HashMap<PathBuf, (usize, usize)>,
    /// Candidates for equal content: same length and extension.
    by_len: HashMap<(u64, String), Vec<usize>>,
    hashes: HashMap<usize, u64>,
    used: HashSet<String>,
    /// References that were served by a file already in the set.
    pub duplicates: usize,
}

impl AssetSet {
    /// Adds the file at the canonical `path` and returns its name in the archive.
    pub fn add(&mut self, path: &Path, media: bool) -> io::Result<&str> {
        if let Some(&(asset, source)) = self.by_path.get(path) {
            self.duplicates += 1;
            let asset = &mut self.assets[asset];
            asset.sources[source].media |= media;
            return Ok(&asset.name);
        }
        let len = File::open(path)?.metadata()?.len();
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let source = Source { path: path.to_owned(), media };
        let index = match self.same_content(path, len, &ext)? {
            Some(i) => {
                self.duplicates += 1;
                self.assets[i].sources.push(source);
                i
            }
            None => {
                let i = self.assets.len();
                let name = unique_name(path, &mut self.used);
                self.assets.push(Asset { name, len, sources: vec![source] });
                self.by_len.entry((len, ext)).or_default().push(i);
                i
            }
        };
        self.by_path.insert(path.to_owned(), (index, self.assets[index].sources.len() - 1));
        Ok(&self.assets[index].name)
    }

    pub fn assets(&self) -> &[Asset] {
        &self.assets
    }

    /// Hashes are computed only for files of equal length, and a match is
    /// confirmed byte by byte.
    fn same_content(&mut self, path: &Path, len: u64, ext: &str) -> io::Result<Option<usize>> {
        let Some(group) = self.by_len.get(&(len, ext.to_owned())) else { return Ok(None) };
        let hash = hash_file(path)?;
        for &i in group {
            let first = &self.assets[i].sources[0].path;
            let other = match self.hashes.get(&i) {
                Some(&h) => h,
                None => *self.hashes.entry(i).or_insert(hash_file(first)?),
            };
            if other == hash && same_bytes(File::open(first)?, File::open(path)?)? {
                return Ok(Some(i));
            }
        }
        self.hashes.insert(self.assets.len(), hash); // about to be pushed by `add`
        Ok(None)
    }
}

fn hash_file(path: &Path) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        match read_full(&mut file, &mut buf)? {
            0 => return Ok(hasher.finish()),
            n => hasher.write(&buf[..n]),
        }
    }
}

/// Whether two streams have the same content.
pub fn same_bytes(a: impl Read, b: impl Read) -> io::Result<bool> {
    const CHUNK: usize = 64 * 1024;
    let (mut a, mut b) = (BufReader::with_capacity(CHUNK, a), BufReader::with_capacity(CHUNK, b));
    let (mut x, mut y) = (vec![0; CHUNK], vec![0; CHUNK]);
    loop {
        let (n, m) = (read_full(&mut a, &mut x)?, read_full(&mut b, &mut y)?);
        if n != m || x[..n] != y[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// Fills `buf` as far as the stream allows.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::testing::TempDir;

    fn file(t: Target) -> (PathBuf, String) {
        match t {
            Target::File { path, suffix } => (path, suffix),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_is_not_a_local_file() {
        let r = Resolver::with_home(Path::new("/d"), None, None);
        let kind = |s| r.resolve(s, s);
        for s in ["https://a/b.png", "//cdn/x.png", "mailto:a@b.c", "ftp://x/y", "HTTP://X/a.png", "tel:1"] {
            assert_eq!(kind(s), Target::Remote, "{s}");
        }
        assert_eq!(kind("data:image/png;base64,AAAA"), Target::Data);
        assert_eq!(kind("  "), Target::Blank);
        assert_eq!(kind("#%E4%B8%AD-a"), Target::Anchor("中-a".into()));
        assert_eq!(kind("C:/x/y.png"), Target::Missing);
        assert_eq!(kind("nope.png"), Target::Missing);
    }

    #[test]
    fn path_spellings() {
        let t = TempDir::new("spellings");
        let (dir, home) = (t.0.join("docs"), t.0.join("home"));
        for f in
            ["docs/img/a.png", "docs/a b.png", "docs/100%25.png", "home/p/h.png", "docs/a#b.png", "top.pdf"]
        {
            let p = t.0.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, f).unwrap();
        }
        let r = Resolver::with_home(&dir, None, Some(home.clone()));
        let get = |s: &str| file(r.resolve(s, s));
        let top = t.0.join("top.pdf");
        assert_eq!(get("img/a.png").0, dir.join("img/a.png"));
        assert_eq!(get("./img/../img/a.png").0, dir.join("img/a.png"));
        assert_eq!(get("a%20b.png").0, dir.join("a b.png"));
        assert_eq!(get("a b.png").0, dir.join("a b.png"));
        assert_eq!(get("100%25.png").0, dir.join("100%25.png"), "literal before decoded");
        assert_eq!(get("~/p/h.png").0, home.join("p/h.png"));
        assert_eq!(get("a#b.png").0, dir.join("a#b.png"));
        assert_eq!(get("../top.pdf#page=2"), (top.clone(), "#page=2".into()));
        assert_eq!(get("../top.pdf?raw=1#x"), (top.clone(), "?raw=1#x".into()));
        let abs = top.display().to_string();
        assert_eq!(get(&abs).0, top);
        if !cfg!(windows) {
            assert_eq!(get(r"img\a.png").0, dir.join("img/a.png"), "note written on Windows");
            assert_eq!(get(r"~\p\h.png").0, home.join("p/h.png"));
            for url in [format!("file://{abs}"), format!("FILE:{abs}"), format!("file://localhost{abs}")] {
                assert_eq!(get(&url).0, top, "{url}");
            }
        }
        assert_eq!(file(r.resolve(r"img/a\.png", "img/a.png")).0, dir.join("img/a.png"));
        assert_eq!(r.resolve("img", "img"), Target::Directory(dir.join("img")));
    }

    #[test]
    fn typora_root_url() {
        let t = TempDir::new("root");
        fs::create_dir_all(t.0.join("static/img")).unwrap();
        fs::create_dir_all(t.0.join("posts")).unwrap();
        fs::write(t.0.join("static/img/a.png"), "a").unwrap();
        let r = Resolver::with_home(&t.0.join("posts"), Some("../static"), None);
        assert_eq!(file(r.resolve("/img/a.png", "/img/a.png")).0, t.0.join("static/img/a.png"));
    }

    #[test]
    fn obsidian_vault_lookup() {
        let t = TempDir::new("vault");
        for d in [".obsidian", "notes/deep", "files/pics"] {
            fs::create_dir_all(t.0.join(d)).unwrap();
        }
        fs::write(t.0.join("files/pics/Shot 1.png"), "a").unwrap();
        let r = Resolver::with_home(&t.0.join("notes/deep"), None, None);
        for s in ["Shot 1.png", "shot%201.png", "pics/Shot 1.png"] {
            assert_eq!(file(r.resolve(s, s)).0, t.0.join("files/pics/Shot 1.png"), "{s}");
        }
        assert_eq!(r.resolve("other/Shot 1.png", "other/Shot 1.png"), Target::Missing);
    }

    #[test]
    fn file_urls() {
        assert_eq!(file_url_path("file:///C:/a/b.png"), Some("C:/a/b.png"));
        assert_eq!(file_url_path("file:///abs/a.png"), Some("/abs/a.png"));
        assert_eq!(file_url_path("file://srv/share/a.png"), Some("//srv/share/a.png"));
        assert_eq!(file_url_path("files/a.png"), None);
    }

    #[test]
    fn portable_names() {
        assert_eq!(portable_name("my note.md"), "my note.md");
        assert_eq!(portable_name("a:b?c*.md"), "a_b_c_.md");
        assert_eq!(portable_name("con.md"), "_con.md");
        assert_eq!(portable_name("COM1"), "_COM1");
        assert_eq!(portable_name("com0.md"), "com0.md");
        assert_eq!(portable_name("trailing. . "), "trailing");
        assert_eq!(portable_name("..."), "note");
        assert_eq!(portable_name("笔记.md"), "笔记.md");
        assert_eq!(link_escape("my (1) 笔记_a.md"), "my%20%281%29%20笔记_a.md");
    }

    #[test]
    fn asset_names_are_safe_and_unique() {
        let mut used = HashSet::new();
        let mut name = |s: &str| unique_name(Path::new(s), &mut used);
        // macOS-style decomposed é (e + U+0301) keeps its combining mark
        assert_eq!(name("/a/cafe\u{301}.png"), "cafe\u{301}.png");
        assert_eq!(name("/a/截图 1.PNG"), "截图_1.png");
        assert_eq!(name("/a/CON.png"), "_CON.png");
        assert_eq!(name("/a/(1)[x]#%&.png"), "_1__x____.png");
        assert_eq!(name("/a/My Pic.PNG"), "My_Pic.png");
        assert_eq!(name("/b/my pic.png"), "my_pic-2.png");
        assert_eq!(name("/c/my_pic.png"), "my_pic-3.png");
        assert_eq!(name("/c/Makefile"), "Makefile");
        assert!(name(&format!("/c/{}.png", "图".repeat(85))).len() < 255);
    }

    #[test]
    fn equal_content_is_stored_once() {
        let t = TempDir::new("dedupe");
        let write = |n: &str, c: &str| {
            fs::write(t.0.join(n), c).unwrap();
            t.0.join(n)
        };
        let (a, b, c, d) =
            (write("a.png", "1"), write("b.png", "1"), write("c.png", "2"), write("d.txt", "1"));
        let mut set = AssetSet::default();
        assert_eq!(set.add(&a, false).unwrap(), "a.png");
        assert_eq!(set.add(&a, true).unwrap(), "a.png");
        assert_eq!(set.add(&b, true).unwrap(), "a.png");
        assert_eq!(set.add(&c, true).unwrap(), "c.png");
        assert_eq!(set.add(&d, false).unwrap(), "d.txt", "a different type keeps its own name");
        assert_eq!((set.assets().len(), set.duplicates), (3, 2));
        assert!(set.assets()[0].sources.iter().all(|s| s.media));
        assert!(set.add(&t.0.join("gone"), true).is_err());
    }
}
