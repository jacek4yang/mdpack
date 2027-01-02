//! Command line. `mdpack FILE.md` without a subcommand still means `pack`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use lexopt::prelude::*;

use crate::config::DEFAULT_TOML;
use crate::diag::Diagnostics;
use crate::{Error, Result, docx, pack, portable};

const USAGE: &str = "\
mdpack: make Markdown portable, or typeset it for Word

USAGE:
    mdpack pack [OPTIONS] <FILE.md>     zip the document with every local file it uses
    mdpack docx [OPTIONS] <FILE.md>     write an editable Word document
    mdpack unpack [OPTIONS] <FILE.docx> recover the Markdown project from a Word document
    mdpack inspect [--json] <FILE.docx> show what a Word document holds and what would come back
    mdpack strip [OPTIONS] <FILE.docx>  remove embedded source from a copy
    mdpack <FILE.md>                    same as `mdpack pack`

PROJECTS AND AGENTS (add --json for one mdpack.result/1 object on stdout):
    mdpack capabilities                 what this build can do: formats, templates, edits, limits
    mdpack schema [NAME]                JSON schemas of results, selectors and patch plans
    mdpack init --template ID DIR       start a project (report, xidian-cyber-survey, xidian-graduate)
    mdpack check DIR                    diagnose a project without writing outputs
    mdpack build DIR --emit docx,pdf    write the DOCX and the PDF
    mdpack preview DIR --pages 1        render PDF pages to PNG with a placement map
    mdpack explain DIR --id ID          where a value and its formatting come from
    mdpack query FILE.docx --selector S find paragraphs, runs and parts in any DOCX
    mdpack patch FILE.docx --plan P -o OUT  guarded, atomic DOCX edits (--dry-run first)
    mdpack diff A.docx B.docx           what changed between two DOCX packages
    mdpack validate FILE.docx           check a DOCX package
    mdpack diagram FILE|- -o OUT.svg    draw one diagram and measure its labels and edges
    mdpack course check DIR             course submission checks

Run `mdpack <COMMAND> --help` for the options.
";

const PACK_USAGE: &str = "\
Zip a Markdown document with every local file it uses, links rewritten.

USAGE:
    mdpack pack [OPTIONS] <FILE.md>

OPTIONS:
    -o, --output <FILE>   Archive to write (default: <FILE stem>.zip next to the document)
    -f, --force           Overwrite the archive if it exists
    -d, --delete          After the archive was compared with the originals, delete the
                          document and its images. Linked files are never deleted, and
                          nothing is deleted while a reference is unresolved
    -n, --dry-run         Show what would be packed (and deleted), write nothing
        --images-only     Leave links to local files alone, pack images and media only
        --strict          Fail if anything is missing or ambiguous
    -v, --verbose         List every packed file
    -q, --quiet           Print warnings and errors only
    -h, --help            Show this help

EXIT STATUS: 0 done, 1 failed, 2 wrong usage, 3 archive written but originals kept
";

const DOCX_USAGE: &str = "\
Typeset a Markdown document as an editable Word document.

USAGE:
    mdpack docx [OPTIONS] <FILE.md>

OPTIONS:
    -o, --output <FILE>   Document to write (default: <FILE stem>.docx next to the source)
    -f, --force           Overwrite the output if it exists
    -c, --config <FILE>   Style configuration. Default: mdpack.toml next to the document,
                          then ~/.config/mdpack/config.toml (%APPDATA%\\mdpack on Windows)
        --portable        Embed the Markdown project and source map in the DOCX
        --embed-fonts     Embed all configured font families for editing
        --no-embed-fonts  Override font.embed in the configuration
        --font-dir PATH   Extra local font directory or ZIP (repeatable)
        --toc             Insert a table of contents
        --print-config    Print the default configuration with comments and exit
        --strict          Fail if anything is missing or only approximated
    -q, --quiet           Print warnings and errors only
    -h, --help            Show this help

EXIT STATUS: 0 done, 1 failed, 2 wrong usage
";

#[derive(Debug)]
enum Command {
    Print(&'static str),
    Pack { options: pack::Options, verbose: bool, quiet: bool },
    Docx { options: docx::Options, quiet: bool },
    Unpack(portable::UnpackOptions),
    Inspect { input: PathBuf, json: bool },
    Strip { input: PathBuf, output: PathBuf, force: bool },
    Agent { name: String, args: Vec<OsString> },
}

pub fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)).and_then(execute) {
        Ok(code) => code,
        Err(Error::Usage(m)) => {
            eprintln!("error: {m}\nTry `mdpack --help`.");
            ExitCode::from(2)
        }
        Err(Error::Failed(m)) => {
            eprintln!("error: {m}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    let mut args = args.into_iter().peekable();
    let name = args.peek().and_then(|a| a.to_str()).map(str::to_owned);
    match name.as_deref() {
        None => Err(Error::Usage("missing command".into())),
        Some("docx") => parse_docx(args.skip(1)),
        Some("pack") => parse_pack(args.skip(1)),
        Some("unpack") => parse_portable(args.skip(1), false),
        Some("strip") => parse_portable(args.skip(1), true),
        Some("inspect") => parse_inspect(args.skip(1)),
        Some(n) if crate::agent::cli::is_agent_command(n) => {
            let mut rest: Vec<OsString> = args.collect();
            rest.remove(0);
            Ok(Command::Agent { name: n.to_owned(), args: rest })
        }
        Some("help" | "-h" | "--help") => Ok(Command::Print(USAGE)),
        Some("-V" | "--version") => Ok(Command::Print(concat!("mdpack ", env!("CARGO_PKG_VERSION"), "\n"))),
        // The previous version had no subcommands.
        Some(_) => parse_pack(args),
    }
}

fn parse_pack(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    let mut parser = lexopt::Parser::from_args(args);
    let mut options = pack::Options::default();
    let (mut input, mut verbose, mut quiet) = (None, false, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Print(PACK_USAGE)),
            Short('o') | Long("output") => options.output = Some(parser.value()?.into()),
            Short('d') | Long("delete") => options.delete = true,
            Short('f') | Long("force") => options.force = true,
            Short('n') | Long("dry-run") => options.dry_run = true,
            Long("images-only") => options.images_only = true,
            Long("strict") => options.strict = true,
            Short('v') | Long("verbose") => verbose = true,
            Short('q') | Long("quiet") => quiet = true,
            Value(v) => set_input(&mut input, v)?,
            other => return Err(other.unexpected().into()),
        }
    }
    options.input = input.ok_or_else(|| Error::Usage("missing input file".into()))?;
    Ok(Command::Pack { options, verbose, quiet })
}

fn parse_docx(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    let mut parser = lexopt::Parser::from_args(args);
    let mut options = docx::Options::default();
    let (mut input, mut quiet) = (None, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Print(DOCX_USAGE)),
            Long("print-config") => return Ok(Command::Print(DEFAULT_TOML)),
            Short('o') | Long("output") => options.output = Some(parser.value()?.into()),
            Short('f') | Long("force") => options.force = true,
            Short('c') | Long("config") => options.config = Some(parser.value()?.into()),
            Long("toc") => options.toc = true,
            Long("portable") => options.portable = true,
            Long("embed-fonts") => options.embed_fonts = Some(true),
            Long("no-embed-fonts") => options.embed_fonts = Some(false),
            Long("font-dir") => options.font_dirs.push(parser.value()?.into()),
            Long("strict") => options.strict = true,
            Short('q') | Long("quiet") => quiet = true,
            Value(v) => set_input(&mut input, v)?,
            other => return Err(other.unexpected().into()),
        }
    }
    options.input = input.ok_or_else(|| Error::Usage("missing input file".into()))?;
    Ok(Command::Docx { options, quiet })
}

const UNPACK_USAGE: &str = "\
Recover a Markdown project (document and pictures) from a Word document.

USAGE:
    mdpack unpack [OPTIONS] <FILE.docx>

A document written with `mdpack docx --portable` carries its project. Edits made
since in Word, WPS or LibreOffice are carried into the Markdown source, changing
only what was edited; unedited blocks come back byte for byte. Any other DOCX is
rebuilt from its content (best effort, reported as such).

OPTIONS:
    -o, --output <DIR>    Project directory to create; it must not exist
                          (default: <FILE stem>-markdown next to the document)
        --original        Restore the project as it was packed, ignoring later edits
        --best-effort     Where an edit cannot be carried into Markdown exactly, keep
                          what can be and list the rest in mdpack-recovery.txt
        --reconstruct     Rebuild from the Word content even if source is embedded
    -h, --help            Show this help

EXIT STATUS: 0 done, 1 failed (nothing written), 2 wrong usage
";
const STRIP_USAGE: &str = "\
Write a copy of a portable Word document without its embedded Markdown project.

USAGE:
    mdpack strip [OPTIONS] <FILE.docx>

OPTIONS:
    -o, --output <FILE>   Copy to write (default: <FILE stem>.clean.docx)
    -f, --force           Overwrite the copy if it exists
    -h, --help            Show this help
";
const INSPECT_USAGE: &str = "\
Show what a Word document holds: properties, content, embedded mdpack source,
its integrity and edit status, and how unpack would recover it. Writes nothing.

USAGE:
    mdpack inspect [--json] <FILE.docx>
";

fn parse_inspect(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    let mut parser = lexopt::Parser::from_args(args);
    let (mut input, mut json) = (None, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Print(INSPECT_USAGE)),
            Long("json") => json = true,
            Value(v) => set_input(&mut input, v)?,
            other => return Err(other.unexpected().into()),
        }
    }
    let input = input.ok_or_else(|| Error::Usage("missing DOCX file".into()))?;
    Ok(Command::Inspect { input, json })
}

fn parse_portable(args: impl IntoIterator<Item = OsString>, strip: bool) -> Result<Command> {
    let mut parser = lexopt::Parser::from_args(args);
    let (mut input, mut output, mut force) = (None, None, false);
    let (mut original, mut best_effort, mut reconstruct) = (false, false, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                return Ok(Command::Print(if strip { STRIP_USAGE } else { UNPACK_USAGE }));
            }
            Short('o') | Long("output") => output = Some(PathBuf::from(parser.value()?)),
            Long("original") if !strip => original = true,
            Long("best-effort") if !strip => best_effort = true,
            Long("reconstruct") if !strip => reconstruct = true,
            Short('f') | Long("force") if strip => force = true,
            Value(v) => set_input(&mut input, v)?,
            other => return Err(other.unexpected().into()),
        }
    }
    let input = input.ok_or_else(|| Error::Usage("missing DOCX file".into()))?;
    if strip {
        let output = output.unwrap_or_else(|| input.with_extension("clean.docx"));
        Ok(Command::Strip { input, output, force })
    } else {
        if original && reconstruct {
            return Err(Error::Usage("--original and --reconstruct exclude each other".into()));
        }
        Ok(Command::Unpack(portable::UnpackOptions { input, output, original, best_effort, reconstruct }))
    }
}

fn set_input(slot: &mut Option<PathBuf>, value: OsString) -> Result<()> {
    if slot.replace(value.into()).is_some() {
        return Err(Error::Usage("only one input file is supported".into()));
    }
    Ok(())
}

fn execute(command: Command) -> Result<ExitCode> {
    let mut diag = Diagnostics::default();
    match command {
        Command::Print(text) => {
            print!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        Command::Agent { name, args } => Ok(crate::agent::cli::run(&name, args)),
        Command::Docx { options, quiet } => {
            let result = docx::run(&options, &mut diag);
            diag.print(&options.input.to_string_lossy());
            let s = result?;
            if !quiet {
                if let Some(c) = &s.config {
                    println!("style from {}", c.display());
                }
                println!("wrote {} ({}, {})", s.output.display(), count(s.pictures, "image"), size(s.bytes));
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Unpack(options) => {
            let s = portable::unpack(&options)?;
            report_unpack(&s);
            Ok(ExitCode::SUCCESS)
        }
        Command::Inspect { input, json } => {
            let r = portable::inspect(&input)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r).map_err(|e| Error::failed(e.to_string()))?);
            } else {
                print!("{}", r.text());
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Strip { input, output, force } => {
            portable::strip(&input, &output, force)?;
            println!("wrote {}", output.display());
            Ok(ExitCode::SUCCESS)
        }
        Command::Pack { options, verbose, quiet } => {
            let result = pack::run(&options, &mut diag);
            diag.print(&options.input.to_string_lossy());
            let s = result?;
            if !quiet {
                report_pack(&options, &s, verbose);
            }
            if let Some(reason) = &s.kept {
                eprintln!("originals kept: {reason}");
                return Ok(ExitCode::from(3));
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn report_pack(options: &pack::Options, s: &pack::Summary, verbose: bool) {
    if verbose || options.dry_run {
        for (file, name) in &s.files {
            println!("  {name}  <-  {}", file.display());
        }
    }
    let mut what = count(s.media, "image");
    if s.linked > 0 {
        what += &format!(", {}", count(s.linked, "linked file"));
    }
    if s.duplicates > 0 {
        what += &format!(", {} left out", count(s.duplicates, "duplicate"));
    }
    if options.dry_run {
        println!("would write {} ({what} + markdown)", s.output.display());
    } else {
        println!("wrote {} ({what} + markdown, {})", s.output.display(), size(s.bytes));
    }
    if !s.deleted.is_empty() {
        let verb = if options.dry_run { "would delete" } else { "deleted" };
        println!("{verb} {}, freeing {}", count(s.deleted.len(), "original"), size(s.freed));
    }
}

fn report_unpack(s: &portable::UnpackSummary) {
    use portable::{Level, Recovery};
    let md = s.markdown.display();
    match s.recovery {
        Recovery::Exact => println!("restored {md} exactly (not edited since it was written)"),
        Recovery::Original => {
            eprintln!("warning: the document was edited; restored the packed original without those edits");
            println!("restored {md} as originally packed");
        }
        Recovery::Reconciled => {
            let mut parts = vec![format!("{} kept", s.reused)];
            for (n, what) in [
                (s.patched, "edited in place"),
                (s.rewritten, "rewritten"),
                (s.inserted, "new"),
                (s.deleted, "deleted"),
                (s.notes, "footnotes changed"),
            ] {
                if n > 0 {
                    parts.push(format!("{n} {what}"));
                }
            }
            println!("restored {md} with the Word edits ({} source blocks)", parts.join(", "));
            if s.legacy {
                eprintln!("note: matched blocks by bookmark only (payload from an older mdpack)");
            }
        }
        Recovery::Reconstructed => {
            let pictures = s.reconstructed.as_ref().map_or(0, |r| r.1);
            println!(
                "rebuilt {md} from the Word content, best effort ({}): no mdpack source was embedded",
                count(pictures, "picture")
            );
        }
    }
    for f in s.findings.iter().filter(|f| f.level > Level::Info) {
        eprintln!("{}: {}", if f.level == Level::Lossy { "lossy" } else { "approximate" }, f.message);
    }
    if let Some(r) = &s.report {
        println!("details in {}", r.display());
    }
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn size(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KiB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn previous_command_line_still_works() {
        let Command::Pack { options, .. } = p(&["a.md", "-d", "-o", "o.zip", "--force"]).unwrap() else {
            panic!()
        };
        assert_eq!(options.input, PathBuf::from("a.md"));
        assert_eq!(options.output, Some("o.zip".into()));
        assert!(options.delete && options.force && !options.dry_run);
        assert!(matches!(p(&["-d", "a.md"]).unwrap(), Command::Pack { .. }));
    }

    #[test]
    fn subcommands_and_combined_flags() {
        let Command::Pack { options, verbose, .. } = p(&["pack", "-dfv", "--output=x.zip", "a.md"]).unwrap()
        else {
            panic!()
        };
        assert!(options.delete && options.force && verbose && options.output == Some("x.zip".into()));
        let Command::Docx { options, .. } = p(&["docx", "a.md", "--toc", "-cs.toml"]).unwrap() else {
            panic!()
        };
        assert!(options.toc && options.config == Some("s.toml".into()));
        assert!(matches!(p(&["docx", "--print-config"]).unwrap(), Command::Print(_)));
    }

    #[test]
    fn usage_errors() {
        for bad in [&[][..], &["a.md", "b.md"], &["a.md", "--nope"], &["a.md", "-o"], &["docx"], &["pack"]] {
            assert!(matches!(p(bad), Err(Error::Usage(_))), "{bad:?}");
        }
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!((size(1), size(2048), size(3 << 20)), ("1 KiB".into(), "2 KiB".into(), "3.0 MiB".into()));
    }
}
