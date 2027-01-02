//! Per-user and project fonts. ZIP members are read in memory, never extracted.
use crate::config::{Config, Fonts};
use crate::{Error, Result};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const MIB: u64 = 1 << 20;
const MAX_FONT: u64 = 96 * MIB;
const MAX_TOTAL: u64 = 384 * MIB;
const MAX_ENTRIES: usize = 4096;

pub fn alias(name: &str) -> &str {
    match name {
        "\u{5b8b}\u{4f53}" => "SimSun",
        "\u{9ed1}\u{4f53}" => "SimHei",
        "\u{6977}\u{4f53}" => "KaiTi",
        "\u{4eff}\u{5b8b}" => "FangSong",
        _ => name,
    }
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

fn font(path: &Path) -> bool {
    matches!(extension(path).as_str(), "ttf" | "otf" | "ttc" | "otc")
}

fn collect(path: &Path, files: &mut Vec<PathBuf>, budget: &mut usize, depth: usize) -> Result<()> {
    if depth > 16 || *budget == 0 {
        return Err(Error::at(path, "font directory too large or too deep"));
    }
    *budget -= 1;
    let kind = fs::metadata(path).map_err(|e| Error::at(path, e))?.file_type();
    if kind.is_dir() {
        let mut paths = Vec::new();
        for item in fs::read_dir(path)? {
            let item = item?;
            if !item.file_type()?.is_symlink() {
                paths.push(item.path());
                if paths.len() > *budget {
                    return Err(Error::at(path, "too many font entries"));
                }
            }
        }
        paths.sort();
        for p in paths {
            collect(&p, files, budget, depth + 1)?;
        }
    } else if kind.is_file() && (font(path) || extension(path) == "zip") {
        files.push(path.to_owned());
    } else if depth == 0 {
        return Err(Error::at(path, "expected a font directory, font file or ZIP"));
    }
    Ok(())
}

/// Search explicit inputs before the per-user directory, then system fonts
/// (loaded separately). The portable project profile excludes the last two.
pub fn local(cfg: &Fonts) -> Result<Vec<Vec<u8>>> {
    let mut roots = cfg.paths.clone();
    if !cfg.project_only {
        if let Some(paths) = std::env::var_os("MDPACK_FONT_DIR") {
            roots.extend(std::env::split_paths(&paths).filter(|p| !p.as_os_str().is_empty()));
        }
        if let Some(path) = Config::user_dir().map(|p| p.join("fonts")).filter(|p| p.is_dir()) {
            roots.push(path);
        }
    }
    let mut budget = MAX_ENTRIES;
    let mut files = Vec::new();
    for root in roots {
        collect(&root, &mut files, &mut budget, 0)?;
    }
    let mut remaining = MAX_TOTAL;
    let mut items = Vec::new();
    let mut read = |reader: &mut dyn Read, size: u64, path: &Path| -> Result<()> {
        let limit = remaining.min(MAX_FONT);
        if size > limit {
            return Err(Error::at(path, "font input exceeds size limit"));
        }
        let mut data = Vec::new();
        reader.take(limit + 1).read_to_end(&mut data)?;
        if data.len() as u64 != size
            || size > limit
            || ttf_parser::fonts_in_collection(&data).unwrap_or(1) > 256
        {
            return Err(Error::at(path, "invalid font size or collection"));
        }
        remaining -= size;
        items.push(data);
        Ok(())
    };
    let mut seen = std::collections::HashSet::new();
    for path in files {
        if !seen.insert(path.clone()) {
            continue;
        }
        let mut file = File::open(&path).map_err(|e| Error::at(&path, e))?;
        let size = file.metadata()?.len();
        if extension(&path) != "zip" {
            read(&mut file, size, &path)?;
            continue;
        }
        if size > MAX_TOTAL {
            return Err(Error::at(&path, "font archive exceeds size limit"));
        }
        let mut zip = zip::ZipArchive::new(file).map_err(|e| Error::at(&path, e))?;
        budget =
            budget.checked_sub(zip.len()).ok_or_else(|| Error::at(&path, "too many font ZIP entries"))?;
        let mut found = false;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| Error::at(&path, e))?;
            let name = entry.enclosed_name().ok_or_else(|| Error::at(&path, "unsafe font ZIP entry"))?;
            if !entry.is_file() || !font(&name) || name.starts_with("__MACOSX") {
                continue;
            }
            let size = entry.size();
            read(&mut entry, size, &path).map_err(|e| Error::at(&name, e))?;
            found = true;
        }
        if !found {
            return Err(Error::at(&path, "no fonts in ZIP"));
        }
    }
    Ok(items)
}
