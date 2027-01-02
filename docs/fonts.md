# Editable fonts in Word reports

The default command writes an editable document with named fonts. Embedding is
optional because full CJK fonts can add tens of MiB. No fonts are downloaded.
Use fonts licensed for use on this computer and for document embedding. The
Windows license alone does not authorize copying system fonts to another
machine or distributing them with an application. See
[Microsoft's font FAQ](https://learn.microsoft.com/typography/fonts/font-faq).
With Windows-only rights, run mdpack on Windows and share the finished document.

## Single-file reports on Linux

Place a ZIP of licensed fonts (or loose TTF, TTC, OTF, OTC files) in
`~/.config/mdpack/fonts/`. No installation, extraction or font-cache refresh
is needed. If set, an absolute `XDG_CONFIG_HOME` replaces `~/.config`.
On Windows use `%APPDATA%\mdpack\fonts` or installed fonts.

```sh
mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/mdpack/fonts"
cp /path/to/licensed-fonts.zip "${XDG_CONFIG_HOME:-$HOME/.config}/mdpack/fonts/"
mdpack docx report.md --embed-fonts --strict
mdpack inspect report.docx --json
```

Check `content.embedded_font_parts` for the number of embedded faces. The
count includes styles, so it can exceed six. To enable embedding by default
for single files, add this setting to the existing font section of
`~/.config/mdpack/config.toml`, or create that file with the following contents.

```toml
[font]
embed = true
```

A style file next to the Markdown or an explicit `-c` replaces the user style
file. Set the option there if applicable. Then `mdpack docx report.md` is
enough. Use `--no-embed-fonts` to override the setting once. Do not use
`--portable` for submission unless the recipient should also get the Markdown
source, linked assets and style configuration. To keep your own archive:

```sh
mdpack docx report.md --embed-fonts --portable -o archive.docx
mdpack unpack archive.docx -o restored
```

## Families and discovery

| Role | Default family | Typical file name |
|---|---|---|
| body | SimSun | simsun.ttc |
| heading | SimHei | simhei.ttf |
| emphasis | KaiTi | simkai.ttf |
| latin | Times New Roman | times.ttf |
| mono | Consolas | consola.ttf |
| math | Cambria Math | cambria.ttc |

Family metadata determines the match. File names do not. Supply regular faces
and, where available, the corresponding bold, italic and bold italic files.
A collection contributes only the requested faces. Each selected static face
is embedded in full so the editor can insert characters not in the source.
The writer checks OpenType OS/2 permissions and refuses missing regular faces,
preview-only, restricted, bitmap-only, variable or invalid faces. It never
relabels a substitute as the requested family. A viewer may still substitute
fonts. Desktop Word (Windows and macOS), Word for the web and WPS have not
been tested for editing, saving or pagination. LibreOffice Writer removed
embedded fonts on a DOCX save in a Linux test. Check the final file again
with `inspect` after editing, or regenerate it from Markdown before submission.

CLI inputs (`--font-dir PATH`, repeatable) precede project paths, then
`MDPACK_FONT_DIR` (a PATH-style list of directories or ZIPs), the user font
directory and installed fonts. Supply one version of each family. ZIP files
are read in memory. The local scan is limited to 4,096 entries, 96 MiB per
font and 384 MiB in total. Keep only font packs in this directory.

Diagrams and SVG text also look for glyphs in the user font directory and
`MDPACK_FONT_DIR` before using the host's font collection. Diagram labels
are drawn as outlines. They do not add embedded Word font parts.

## Projects

Set `embed = true` in `[font]` in the project manifest or use the CLI.
Optional `fonts = ["fonts.zip"]` under `[project]` resolves relative to the
project. Keep licensed files out of version control. The portable font profile
uses only declared and explicit inputs for DOCX and also allows the built-in
PDF fonts. The PDF engine handles its own embedding and substitutions.

```sh
mdpack check . --embed-fonts --no-layout --json
mdpack build . --emit docx,pdf --embed-fonts --json
```

Check the reported families and styles in `data.docx_fonts`. A failed DOCX
export leaves any prior DOCX intact. Local hyperlinks are relative to the
output location. Sending only a DOCX does not transfer linked files as
clickable attachments.
