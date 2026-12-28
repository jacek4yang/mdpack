//! Three-line tables with content-based column widths.

use std::fmt::Write;

use super::xml::{spacer, style};
use crate::Result;
use crate::config::{Config, TableAlign, TableWidth};
use crate::markdown::ast::{Align, Block, BlockKind, Cell, Inline, Length, Row, Table};
use crate::text::{char_width, is_cjk};

#[derive(Debug, Clone, Copy)]
pub struct CellPlace {
    /// Usable width in twips.
    pub width: i32,
    pub align: Align,
    pub header: bool,
    /// Keep with the next row on one page.
    pub keep_next: bool,
    /// The table only fits in smaller type.
    pub small: bool,
}

/// Writes the paragraphs of one cell; implemented by the body writer.
pub trait CellRenderer {
    fn render_cell(&mut self, cell: &Cell<'_>, place: CellPlace, out: &mut String) -> Result<()>;
}

/// Space between a cell's edge and its text, in twips.
pub const PADDING: i32 = 90;
pub const VERTICAL_PADDING: i32 = 40;
/// Word refuses tables with more columns.
const MAX_COLUMNS: usize = 63;

/// Writes one `<w:tbl>`. `avail` is the usable width and `indent` the left offset, in twips.
pub fn write_table(
    out: &mut String,
    table: &Table<'_>,
    avail: i32,
    indent: i32,
    cfg: &Config,
    cells: &mut dyn CellRenderer,
) -> Result<()> {
    let mut grid = Grid::new(table);
    if grid.columns == 0 {
        return Ok(());
    }
    let widths = grid.widths(avail, cfg);
    let total: i32 = widths.iter().sum();
    let head = table.head.len();

    let place = if indent == 0 {
        "<w:jc w:val=\"center\"/>".into()
    } else {
        format!("<w:tblInd w:w=\"{indent}\" w:type=\"dxa\"/>")
    };
    let _ = write!(
        out,
        "<w:tbl><w:tblPr><w:tblStyle w:val=\"{}\"/><w:tblW w:w=\"{total}\" w:type=\"dxa\"/>{place}<w:tblBorders>",
        style::THREE_LINE
    );
    border(out, "top", cfg.table.top_rule);
    border(out, "bottom", cfg.table.bottom_rule);
    let (look, first) = if head > 0 { ("0420", 1) } else { ("0400", 0) };
    let _ = write!(
        out,
        "</w:tblBorders><w:tblLayout w:type=\"fixed\"/><w:tblCellMar><w:top w:w=\"{VERTICAL_PADDING}\" w:type=\"dxa\"/><w:left w:w=\"{PADDING}\" w:type=\"dxa\"/>\
         <w:bottom w:w=\"{VERTICAL_PADDING}\" w:type=\"dxa\"/><w:right w:w=\"{PADDING}\" w:type=\"dxa\"/></w:tblCellMar><w:tblLook w:val=\"{look}\" w:firstRow=\"{first}\" \
         w:lastRow=\"0\" w:firstColumn=\"0\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\"/></w:tblPr><w:tblGrid>"
    );
    for w in &widths {
        let _ = write!(out, "<w:gridCol w:w=\"{w}\"/>");
    }
    out.push_str("</w:tblGrid>");

    let count = grid.rows.len();
    let short = |r: usize| grid.rows[r].iter().all(|s| s.is_short(&widths));
    let keep_all = count <= cfg.table.keep_rows && (0..count).all(short);
    for (r, slots) in grid.rows.iter().enumerate() {
        let header = r < head;
        // The head never stands alone at the bottom of a page.
        let keep_next = r + 1 < count && short(r) && short(r + 1) && (header || keep_all || r + 2 == count);
        out.push_str("<w:tr><w:trPr>");
        if short(r) {
            out.push_str("<w:cantSplit/>");
        }
        if header {
            out.push_str("<w:tblHeader/>");
        }
        out.push_str("</w:trPr>");
        for slot in slots {
            let width: i32 = widths[slot.column..slot.column + slot.span].iter().sum();
            let _ = write!(out, "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>");
            if slot.span > 1 {
                let _ = write!(out, "<w:gridSpan w:val=\"{}\"/>", slot.span);
            }
            match slot.merge {
                Merge::None => {}
                Merge::Start => out.push_str("<w:vMerge w:val=\"restart\"/>"),
                Merge::Continue => out.push_str("<w:vMerge/>"),
            }
            if header && (r + 1 == head || slot.ends_at == r) {
                out.push_str("<w:tcBorders>");
                if r + 1 == head {
                    border(out, "bottom", cfg.table.header_rule);
                } else if slot.span > 1 && slot.merge == Merge::None {
                    // Groups in a multi-level head get a hairline of their own.
                    border(out, "bottom", cfg.table.header_rule.min(0.5));
                }
                if out.ends_with("<w:tcBorders>") {
                    out.truncate(out.len() - "<w:tcBorders>".len());
                } else {
                    out.push_str("</w:tcBorders>");
                }
            }
            out.push_str("<w:vAlign w:val=\"center\"/></w:tcPr>");
            let start = out.len();
            if let Some(cell) = slot.cell {
                let align = match table.aligns.get(slot.column).copied().unwrap_or_default() {
                    Align::None if slot.span > 1 && header => Align::Center,
                    Align::None if cfg.table.align == TableAlign::Center => Align::Center,
                    Align::None => Align::Left,
                    align => align,
                };
                let small = grid.columns >= 6 && width < 1800;
                let place =
                    CellPlace { width: (width - 2 * PADDING).max(1), align, header, keep_next, small };
                cells.render_cell(cell, place, out)?;
                for cell in slot.overflow {
                    cells.render_cell(cell, place, out)?;
                }
            }
            // Every cell must end with a paragraph.
            if out.len() == start {
                let name = if header { style::TABLE_HEAD } else { style::TABLE_TEXT };
                let _ = write!(out, "<w:p><w:pPr><w:pStyle w:val=\"{name}\"/></w:pPr></w:p>");
            } else if out.ends_with("</w:tbl>") {
                spacer(out);
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

/// Border weight in points; Word counts eighths.
fn border(out: &mut String, side: &str, points: f32) {
    let eighths = (points * 8.0).round() as i32;
    let _ = if eighths > 0 {
        write!(
            out,
            "<w:{side} w:val=\"single\" w:sz=\"{}\" w:space=\"0\" w:color=\"000000\"/>",
            eighths.max(2)
        )
    } else {
        write!(out, "<w:{side} w:val=\"nil\"/>")
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Merge {
    None,
    Start,
    Continue,
}

/// One `<w:tc>`: a cell, the continuation of one from above, or padding.
#[derive(Debug)]
struct Slot<'t, 'a> {
    column: usize,
    span: usize,
    merge: Merge,
    cell: Option<&'t Cell<'a>>,
    /// Cells beyond Word's column limit, appended to the last one it allows.
    overflow: &'t [Cell<'a>],
    /// Last row covered by the cell.
    ends_at: usize,
    extent: Extent,
}

impl Slot<'_, '_> {
    /// Rows that could outgrow a page must be allowed to break.
    fn is_short(&self, widths: &[i32]) -> bool {
        let width: i32 = widths[self.column..self.column + self.span].iter().sum();
        self.extent.total / (width as f32).max(1.0) < 24.0 && self.extent.lines < 24
    }
}

#[derive(Debug)]
struct Grid<'t, 'a> {
    rows: Vec<Vec<Slot<'t, 'a>>>,
    columns: usize,
}

impl<'t, 'a> Grid<'t, 'a> {
    /// Lay the cells out on a rectangular grid, like a browser does.
    fn new(table: &'t Table<'a>) -> Self {
        let source: Vec<&Row<'a>> = table.head.iter().chain(&table.body).collect();
        let count = source.len();
        // For every column: how many more rows it is covered by which slot from above.
        let mut covered: Vec<(usize, usize)> = Vec::new();
        let mut rows = Vec::with_capacity(count);
        let mut columns = table.aligns.len().min(MAX_COLUMNS);
        for (r, row) in source.into_iter().enumerate() {
            let mut slots: Vec<Slot<'t, 'a>> = Vec::with_capacity(columns.max(row.len()));
            let mut column = 0;
            let mut cells = row.iter();
            loop {
                if let Some(&(left, span)) = covered.get(column).filter(|c| c.0 > 0) {
                    slots.push(Slot {
                        column,
                        span,
                        merge: Merge::Continue,
                        cell: None,
                        overflow: &[],
                        ends_at: r + left - 1,
                        extent: Extent::default(),
                    });
                    covered[column].0 -= 1;
                    column += span;
                    continue;
                }
                if column >= MAX_COLUMNS {
                    if let Some(last) = slots.last_mut() {
                        last.overflow = cells.as_slice();
                    }
                    break;
                }
                let Some(cell) = cells.next() else {
                    // Go on only while cells from above remain further right.
                    match covered.iter().skip(column).position(|c| c.0 > 0) {
                        Some(gap) => {
                            slots.push(padding(column, gap, r));
                            column += gap;
                            continue;
                        }
                        None => break,
                    }
                };
                let free =
                    (column..MAX_COLUMNS).take_while(|&c| covered.get(c).is_none_or(|c| c.0 == 0)).count();
                let span = (cell.col_span.max(1) as usize).min(free);
                // `rowspan=0` means "to the end".
                let tall =
                    if cell.row_span == 0 { count - r } else { (cell.row_span as usize).min(count - r) };
                if covered.len() < column + span {
                    covered.resize(column + span, (0, 0));
                }
                covered[column] = (tall - 1, span);
                slots.push(Slot {
                    column,
                    span,
                    merge: if tall > 1 { Merge::Start } else { Merge::None },
                    cell: Some(cell),
                    overflow: &[],
                    ends_at: r + tall - 1,
                    extent: Extent::default(),
                });
                column += span;
            }
            columns = columns.max(column);
            rows.push(slots);
        }
        for (r, slots) in rows.iter_mut().enumerate() {
            let end = slots.last().map_or(0, |s| s.column + s.span);
            if end < columns {
                slots.push(padding(end, columns - end, r));
            }
        }
        Self { rows, columns }
    }

    /// Column widths in twips, adding up exactly to the table width.
    fn widths(&mut self, avail: i32, cfg: &Config) -> Vec<i32> {
        let n = self.columns;
        let em = cfg.size.table.twips() as f32;
        let pad = 2.0 * PADDING as f32 + 10.0;
        let room = avail as f32;
        let mut natural = vec![0f32; n];
        let mut minimum = vec![0f32; n];
        let mut wide = Vec::new();
        for (r, slots) in self.rows.iter_mut().enumerate() {
            for (s, slot) in slots.iter_mut().enumerate() {
                let Some(cell) = slot.cell else { continue };
                let share = room * slot.span as f32 / n as f32;
                slot.extent = Measure { em, share, room }.blocks(&cell.blocks);
                if slot.span == 1 {
                    let c = slot.column;
                    natural[c] = natural[c].max(slot.extent.natural + pad);
                    minimum[c] = minimum[c].max(slot.extent.minimum + pad);
                } else {
                    wide.push((r, s));
                }
            }
        }
        // Spanning cells widen their columns only by what these lack together.
        for (r, s) in wide {
            let slot = &self.rows[r][s];
            let range = slot.column..slot.column + slot.span;
            for (list, need) in [(&mut natural, slot.extent.natural), (&mut minimum, slot.extent.minimum)] {
                let have: f32 = list[range.clone()].iter().sum();
                let extra = (need + pad - have).max(0.0) / slot.span as f32;
                list[range.clone()].iter_mut().for_each(|w| *w += extra);
            }
        }
        for (w, m) in natural.iter_mut().zip(&minimum) {
            *w = w.max(*m).max(pad + em);
        }
        round_to(&distribute(&natural, &minimum, room, cfg.table.width), avail)
    }
}

fn padding<'t, 'a>(column: usize, span: usize, row: usize) -> Slot<'t, 'a> {
    Slot {
        column,
        span,
        merge: Merge::None,
        cell: None,
        overflow: &[],
        ends_at: row,
        extent: Extent::default(),
    }
}

/// Choose widths between the longest unbreakable word and the unwrapped text.
fn distribute(natural: &[f32], minimum: &[f32], room: f32, mode: TableWidth) -> Vec<f32> {
    let n = natural.len() as f32;
    let sum: f32 = natural.iter().sum();
    if sum <= room {
        // Everything fits on one line: add air, half of it evenly.
        let target = match mode {
            TableWidth::Full => room,
            TableWidth::Auto => match (sum * 1.25).max(room * 0.6) {
                t if t > room * 0.85 => room,
                t => t,
            },
        };
        let extra = target - sum;
        return natural.iter().map(|w| w + extra * (0.5 / n + 0.5 * w / sum)).collect();
    }
    let least: f32 = minimum.iter().sum();
    if least >= room {
        // Even single words do not fit: shrink, sparing the narrow columns.
        let weights: Vec<f32> = minimum.iter().map(|m| m.sqrt()).collect();
        let scale = room / weights.iter().sum::<f32>();
        return weights.iter().map(|w| w * scale).collect();
    }
    // Water-filling: columns below an equal share keep their natural width …
    let mut widths = vec![0f32; natural.len()];
    let mut order: Vec<usize> = (0..natural.len()).collect();
    order.sort_by(|&a, &b| natural[a].total_cmp(&natural[b]));
    let mut left = room;
    let mut open: Vec<usize> = Vec::new();
    for (i, &c) in order.iter().enumerate() {
        if open.is_empty() && natural[c] <= left / (order.len() - i) as f32 {
            widths[c] = natural[c];
            left -= natural[c];
        } else {
            open.push(c);
        }
    }
    // … and the long ones share the rest by the root of their length, but never
    // fall below their longest word.
    loop {
        let weight: f32 = open.iter().map(|&c| natural[c].sqrt()).sum();
        let before = open.len();
        let mut fixed = 0.0;
        open.retain(|&c| {
            let w = left * natural[c].sqrt() / weight;
            widths[c] = w.max(minimum[c]);
            if w < minimum[c] {
                fixed += minimum[c];
            }
            w >= minimum[c]
        });
        left -= fixed;
        if open.len() == before || open.is_empty() {
            break;
        }
    }
    let total: f32 = widths.iter().sum();
    widths.iter().map(|w| w * room / total).collect()
}

/// Whole twips whose sum is the rounded total (at most `limit`).
fn round_to(widths: &[f32], limit: i32) -> Vec<i32> {
    let mut out = Vec::with_capacity(widths.len());
    let (mut exact, mut used) = (0f32, 0i32);
    for w in widths {
        exact += w;
        let edge = (exact.round() as i32).min(limit).max(used + 1);
        out.push(edge - used);
        used = edge;
    }
    out
}

/// Estimated size of a cell's content in twips.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Extent {
    /// Longest line without wrapping.
    natural: f32,
    /// Longest piece that cannot be broken.
    minimum: f32,
    /// Length of all lines together.
    total: f32,
    lines: usize,
}

impl Extent {
    fn stack(&mut self, other: Self, indent: f32) {
        self.natural = self.natural.max(other.natural + indent);
        self.minimum = self.minimum.max(other.minimum + indent);
        self.total += other.total;
        self.lines += other.lines;
    }
}

#[derive(Debug, Clone, Copy)]
struct Measure {
    em: f32,
    /// Width assumed for images of unknown size.
    share: f32,
    room: f32,
}

impl Measure {
    fn blocks(self, blocks: &[Block<'_>]) -> Extent {
        let mut e = Extent::default();
        for b in blocks {
            match &b.kind {
                BlockKind::Paragraph(i) | BlockKind::Heading { content: i, .. } => {
                    e.stack(self.inlines(i), 0.0)
                }
                BlockKind::Quote { blocks, .. }
                | BlockKind::Aligned { blocks, .. }
                | BlockKind::FootnoteDefinition { blocks, .. } => e.stack(self.blocks(blocks), 0.0),
                BlockKind::List(l) => {
                    for item in &l.items {
                        e.stack(self.blocks(&item.blocks), 2.0 * self.em);
                    }
                }
                BlockKind::Code { text, .. } => {
                    let mut line = Line::new(self);
                    for l in text.lines() {
                        line.text(l, true, 1.0);
                        line.end();
                    }
                    let mut code = line.finish();
                    // Code may be broken anywhere.
                    code.minimum = code.minimum.min(self.share);
                    e.stack(code, 0.0);
                }
                BlockKind::Math(tex) => {
                    let w = self.math(tex);
                    e.stack(Extent { natural: w, minimum: w, total: w, lines: 1 }, 0.0);
                }
                BlockKind::Table(t) => {
                    let columns = t.head.iter().chain(&t.body).map(Vec::len).max().unwrap_or(0);
                    let mut inner = Extent::default();
                    for row in t.head.iter().chain(&t.body) {
                        let mut wide = Extent::default();
                        for c in row {
                            let c = self.blocks(&c.blocks);
                            wide.natural += c.natural;
                            wide.minimum += c.minimum;
                            wide.total += c.total;
                            wide.lines = wide.lines.max(c.lines);
                        }
                        inner.stack(wide, 0.0);
                    }
                    e.stack(inner, (columns as i32 * 2 * PADDING) as f32);
                }
                BlockKind::Rule | BlockKind::PageBreak | BlockKind::Toc => e.lines += 1,
            }
        }
        e
    }

    fn inlines(self, inlines: &[Inline<'_>]) -> Extent {
        let mut line = Line::new(self);
        line.inlines(inlines, 1.0);
        line.finish()
    }

    /// Rough width of a formula: its visible characters, fractions halved.
    fn math(self, tex: &str) -> f32 {
        let mut count = 0.0f32;
        let mut chars = tex.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let mut name = String::new();
                    while let Some(l) = chars.next_if(char::is_ascii_alphabetic) {
                        name.push(l);
                    }
                    count += match name.as_str() {
                        "frac" | "dfrac" | "tfrac" | "begin" | "end" | "left" | "right" | "mathbf"
                        | "mathrm" | "text" | "sqrt" => 0.3,
                        "" => {
                            chars.next();
                            0.3
                        }
                        _ => 1.1,
                    };
                }
                '{' | '}' | '^' | '_' | '&' => {}
                c if c.is_whitespace() => {}
                '=' | '+' | '-' | '<' | '>' => count += 1.2,
                c if is_cjk(c) => count += 1.0,
                _ => count += 0.55,
            }
        }
        (count * self.em).min(self.room * 0.8)
    }
}

/// Accumulates the words of one line.
#[derive(Debug)]
struct Line {
    measure: Measure,
    extent: Extent,
    line: f32,
    word: f32,
}

impl Line {
    fn new(measure: Measure) -> Self {
        Self { measure, extent: Extent::default(), line: 0.0, word: 0.0 }
    }

    fn inlines(&mut self, inlines: &[Inline<'_>], scale: f32) {
        for i in inlines {
            match i {
                Inline::Text(t) => self.text(t, false, scale),
                Inline::Code(t) => self.text(t, true, scale),
                Inline::Math { tex, .. } => {
                    let w = self.measure.math(tex);
                    self.solid(w);
                }
                Inline::Styled { content, .. } | Inline::Link { content, .. } => {
                    self.inlines(content, scale * 1.03)
                }
                Inline::Image(image) => {
                    let share = self.measure.share;
                    let w = match image.width {
                        Some(Length::Pixels(px)) => px * 15.0,
                        Some(Length::Relative(f)) => f * share,
                        None => share * 0.9,
                    };
                    self.solid(w.min(self.measure.room * 0.8));
                }
                Inline::FootnoteReference(_) => self.solid(0.5 * self.measure.em),
                Inline::SoftBreak => self.text(" ", false, scale),
                Inline::LineBreak => self.end(),
            }
        }
    }

    fn text(&mut self, s: &str, mono: bool, scale: f32) {
        for c in s.chars() {
            let w = char_width(c, mono) * self.measure.em * scale;
            self.line += w;
            if c.is_whitespace() || is_cjk(c) {
                self.end_word();
                if is_cjk(c) {
                    // One character plus the punctuation that must stay with it.
                    self.extent.minimum = self.extent.minimum.max(2.0 * w);
                }
            } else {
                self.word += w;
                if matches!(c, '-' | '/' | '–') {
                    self.end_word();
                }
            }
        }
    }

    /// Something that never breaks.
    fn solid(&mut self, w: f32) {
        self.line += w;
        self.word += w;
    }

    fn end_word(&mut self) {
        self.extent.minimum = self.extent.minimum.max(self.word);
        self.word = 0.0;
    }

    fn end(&mut self) {
        self.end_word();
        self.extent.natural = self.extent.natural.max(self.line);
        self.extent.total += self.line;
        self.extent.lines += 1;
        self.line = 0.0;
    }

    fn finish(mut self) -> Extent {
        if self.line > 0.0 || self.extent.lines == 0 {
            self.end();
        }
        self.extent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docx::xml::text_element;

    struct Plain;

    impl CellRenderer for Plain {
        fn render_cell(&mut self, cell: &Cell<'_>, place: CellPlace, out: &mut String) -> Result<()> {
            for b in &cell.blocks {
                let BlockKind::Paragraph(inlines) = &b.kind else { continue };
                out.push_str("<w:p>");
                if place.keep_next {
                    out.push_str("<w:pPr><w:keepNext/></w:pPr>");
                }
                for i in inlines {
                    if let Inline::Text(t) = i {
                        out.push_str("<w:r>");
                        text_element(out, t);
                        out.push_str("</w:r>");
                    }
                }
                out.push_str("</w:p>");
            }
            Ok(())
        }
    }

    fn cell(text: &str, col_span: u32, row_span: u32) -> Cell<'static> {
        let text = Inline::Text(text.to_owned().into());
        Cell { blocks: vec![Block { kind: BlockKind::Paragraph(vec![text]), offset: 0 }], col_span, row_span }
    }

    fn row(cells: &[&str]) -> Row<'static> {
        cells.iter().map(|c| cell(c, 1, 1)).collect()
    }

    fn render(head: Vec<Row<'static>>, body: Vec<Row<'static>>, avail: i32) -> String {
        let mut out = String::new();
        let table = Table { aligns: Vec::new(), head, body };
        write_table(&mut out, &table, avail, 0, &Config::default(), &mut Plain).unwrap();
        out
    }

    fn numbers(xml: &str, element: &str) -> Vec<i32> {
        let open = format!("<w:{element} w:w=\"");
        xml.split(&open).skip(1).map(|s| s[..s.find('"').unwrap()].parse().unwrap()).collect()
    }

    #[test]
    fn grid_and_cells_agree() {
        let xml =
            render(vec![row(&["a", "b", "长长的标题"])], vec![row(&["1", "2"]), row(&["1", "2", "3"])], 8000);
        let grid = numbers(&xml, "gridCol");
        assert_eq!(grid.len(), 3);
        assert_eq!(numbers(&xml, "tblW"), [grid.iter().sum::<i32>()]);
        // Ragged row: the padding cell takes the last column.
        assert_eq!(numbers(&xml, "tcW"), grid.repeat(3));
        assert_eq!(xml.matches("<w:tblHeader/>").count(), 1);
        assert_eq!(xml.matches("<w:tc>").count(), xml.matches("</w:p></w:tc>").count());
        assert!(!xml.contains("insideV") && !xml.contains("<w:left w:val"));
    }

    #[test]
    fn long_text_takes_the_room_short_columns_do_not_need() {
        let long = "很长的说明文字，".repeat(30);
        let xml = render(vec![row(&["编号", "说明"])], vec![row(&["1", &long])], 8000);
        let grid = numbers(&xml, "gridCol");
        assert_eq!(grid.iter().sum::<i32>(), 8000);
        assert!(grid[0] < 1200 && grid[0] >= 2 * 180, "{grid:?}");
    }

    #[test]
    fn unbreakable_words_are_respected() {
        let text = "several ordinary words that wrap nicely ".repeat(9);
        let xml =
            render(Vec::new(), vec![row(&[&text, "https_example_com_a_very_long_identifier", &text])], 9000);
        let grid = numbers(&xml, "gridCol");
        assert_eq!(grid.iter().sum::<i32>(), 9000);
        assert!(grid[1] > 40 * 80, "{grid:?}");
        assert!(xml.contains("w:firstRow=\"0\"") && !xml.contains("tblHeader"));
    }

    #[test]
    fn spans_become_grid_spans_and_vertical_merges() {
        let head = vec![vec![cell("k", 1, 2), cell("group", 2, 1)], row(&["x", "y"])];
        let body = vec![vec![cell("a", 1, 2), cell("1", 1, 1), cell("2", 1, 1)], row(&["3", "4"])];
        let xml = render(head, body, 9000);
        assert_eq!(numbers(&xml, "gridCol").len(), 3);
        assert_eq!(xml.matches("<w:gridSpan w:val=\"2\"/>").count(), 1);
        assert_eq!(xml.matches("w:val=\"restart\"").count(), 2);
        assert_eq!(xml.matches("<w:vMerge/>").count(), 2);
        assert_eq!(xml.matches("<w:tblHeader/>").count(), 2);
    }

    #[test]
    fn hostile_spans_stay_within_words_limits() {
        let wide: Vec<String> = (0..70).map(|i| format!("c{i}.")).collect();
        let wide: Vec<&str> = wide.iter().map(String::as_str).collect();
        let body = vec![vec![cell("a", 1000, 1000), cell("b", 0, 0)], row(&wide), vec![]];
        let xml = render(Vec::new(), body, 9000);
        assert_eq!(numbers(&xml, "gridCol").len(), MAX_COLUMNS);
        assert!(xml.contains(">b<"), "nothing is dropped");
        let xml = render(Vec::new(), vec![row(&wide)], 9000);
        assert!((0..70).all(|i| xml.contains(&format!(">c{i}.<"))));
    }

    #[test]
    fn many_rows_are_fast() {
        let body: Vec<_> = (0..20_000).map(|_| row(&["数据", "1234", "text"])).collect();
        let start = std::time::Instant::now();
        let xml = render(vec![row(&["a", "b", "c"])], body, 9000);
        assert!(start.elapsed().as_secs() < 5);
        assert_eq!(
            xml.matches("<w:keepNext/>").count(),
            6,
            "only head and penultimate row of a long table are glued"
        );
    }
}
