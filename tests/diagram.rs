//! Every diagram family with Chinese labels, end to end.
#![cfg(feature = "diagrams")]

use std::path::{Path, PathBuf};

use mdpack::config::Config;
use mdpack::diagram::{is_diagram, render};
use mdpack::picture::{Bytes, Picture};

fn samples() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/diagrams");
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files
}

fn draw(path: &Path) -> Result<Picture, String> {
    let lang = match path.extension().and_then(|e| e.to_str()) {
        Some("mmd") => "mermaid",
        Some(other) => other,
        None => "",
    };
    render(lang, &std::fs::read_to_string(path).unwrap(), &Config::default())
}

/// Set `MDPACK_DIAGRAMS=dir` to keep the drawings for a look.
#[test]
fn every_family_is_drawn() {
    let keep = std::env::var_os("MDPACK_DIAGRAMS").map(PathBuf::from);
    for path in samples() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let p = draw(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(p.width > 60.0 && p.height > 30.0, "{name}: {} x {}", p.width, p.height);
        let Bytes::Memory(png) = &p.data else { panic!() };
        if let Some(dir) = &keep {
            std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
            if let Some(Bytes::Memory(svg)) = &p.svg {
                std::fs::write(dir.join(format!("{name}.svg")), svg).unwrap();
            }
            eprintln!("{name}: {:.0} x {:.0} pt, vector {}", p.width, p.height, p.svg.is_some());
        }
    }
}

#[test]
fn languages() {
    assert!(is_diagram("mermaid") && is_diagram("Mermaid") && is_diagram("flow") && is_diagram("sequence"));
    assert!(!is_diagram("rust") && !is_diagram(""));
}

#[test]
fn mistakes_are_short_messages() {
    let cfg = Config::default();
    for (lang, source) in [
        ("mermaid", "flowchart TB\n  A --> \n  B[unclosed"),
        ("mermaid", "nonsense\n1 2 3"),
        ("mermaid", ""),
        ("flow", "a->b"),
        ("sequence", "???"),
    ] {
        let e = render(lang, source, &cfg).unwrap_err();
        assert!(!e.is_empty() && e.len() < 400 && !e.contains('\n'), "{e:?}");
    }
}
