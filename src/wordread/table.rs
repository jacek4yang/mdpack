//! Tables: GFM where the table is simple, HTML otherwise.

use roxmltree::Node;

use super::Severity;
use super::convert::{Converter, Para, equation_number};
use super::inline::{self, Mode, Piece};
use super::styles::{Role, is_w, toggle, wattr, wchild, wval};
use crate::Result;

#[derive(Debug)]
struct Cell<'a, 'i> {
    nodes: Vec<Node<'a, 'i>>,
    col: usize,
    colspan: usize,
    rowspan: usize,
    /// Covered by a vertical merge from above.
    merged: bool,
}

#[derive(Debug)]
struct Row<'a, 'i> {
    cells: Vec<Cell<'a, 'i>>,
    header: bool,
}

fn unwrap_into<'a, 'i>(n: Node<'a, 'i>, tag: &str, accept: bool, out: &mut Vec<Node<'a, 'i>>) {
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            t if t == tag => out.push(c),
            "sdt" => {
                if let Some(content) = wchild(c, "sdtContent") {
                    unwrap_into(content, tag, accept, out);
                }
            }
            "customXml" | "ins" | "moveTo" if accept || c.tag_name().name() == "customXml" => {
                unwrap_into(c, tag, accept, out)
            }
            "del" | "moveFrom" if !accept => unwrap_into(c, tag, accept, out),
            _ => {}
        }
    }
}

/// Paragraphs and tables of a cell, through content controls and wrappers.
fn cell_blocks<'a, 'i>(n: Node<'a, 'i>, accept: bool, out: &mut Vec<Node<'a, 'i>>) {
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "p" | "tbl" => out.push(c),
            "sdt" => {
                if let Some(content) = wchild(c, "sdtContent") {
                    cell_blocks(content, accept, out);
                }
            }
            "customXml" => cell_blocks(c, accept, out),
            "ins" | "moveTo" if accept => cell_blocks(c, accept, out),
            "del" | "moveFrom" if !accept => cell_blocks(c, accept, out),
            _ => {}
        }
    }
}

impl<'d> Converter<'d> {
    pub(super) fn table(&mut self, tbl: Node) -> Result<String> {
        if !self.enter() {
            return Ok(String::new());
        }
        let r = self.table_inner(tbl);
        self.leave();
        r
    }

    fn table_inner(&mut self, tbl: Node) -> Result<String> {
        let rows = self.grid(tbl);
        if rows.is_empty() {
            return Ok(String::new());
        }
        let ncols = rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.col + c.colspan).max().unwrap_or(0))
            .max()
            .unwrap_or(0);
        // A numbered display equation laid out as a one-row table.
        if rows.len() == 1 {
            if let Some(md) = self.equation_table(&rows[0])? {
                return Ok(md);
            }
            let live: Vec<&Cell> = rows[0].cells.iter().filter(|c| !c.merged).collect();
            if live.len() == 1 {
                self.issue(Severity::Approximate, "a one-cell table became ordinary paragraphs", None);
                let nodes = live[0].nodes.clone();
                return self.blocks(&nodes);
            }
        }
        // Analyse every cell's paragraphs once.
        let mut analysed: Vec<Vec<Vec<Para>>> = Vec::new();
        let mut simple =
            rows.iter().all(|r| r.cells.iter().all(|c| c.colspan == 1 && c.rowspan == 1 && !c.merged))
                && rows
                    .iter()
                    .all(|r| r.cells.len() == ncols && r.cells.iter().enumerate().all(|(k, c)| c.col == k));
        for row in &rows {
            let mut cells = Vec::new();
            for cell in &row.cells {
                let mut paras = Vec::new();
                for n in &cell.nodes {
                    if is_w(*n, "p") {
                        let para = self.analyze(*n)?;
                        paras.push(para);
                    } else {
                        simple = false;
                    }
                }
                let nonblank: Vec<&Para> = paras.iter().filter(|p| !p.line.is_blank()).collect();
                if nonblank.iter().any(|p| {
                    p.num.is_some()
                        || p.line.checkbox.is_some()
                        || !p.line.floating.is_empty()
                        || matches!(p.role, Role::Heading(_) | Role::Quote)
                        || (p.is_code() && (nonblank.len() > 1 || p.line.code.contains('\n')))
                }) {
                    simple = false;
                }
                cells.push(paras);
            }
            analysed.push(cells);
        }
        self.counts.tables += 1;
        if simple {
            return Ok(self.gfm(&rows, &analysed, ncols));
        }
        self.counts.html_tables += 1;
        self.html(&rows, &mut analysed)
    }

    fn grid<'a, 'i>(&mut self, tbl: Node<'a, 'i>) -> Vec<Row<'a, 'i>> {
        let accept = true;
        let mut trs = Vec::new();
        unwrap_into(tbl, "tr", accept, &mut trs);
        let mut rows: Vec<Row> = Vec::new();
        for (ri, tr) in trs.iter().enumerate() {
            let trpr = wchild(*tr, "trPr");
            let before: usize =
                trpr.and_then(|t| wval(t, "gridBefore")).and_then(|v| v.parse().ok()).unwrap_or(0);
            let header = trpr.and_then(|t| toggle(t, "tblHeader")).unwrap_or(false);
            let mut tcs = Vec::new();
            unwrap_into(*tr, "tc", accept, &mut tcs);
            let mut col = before.min(64);
            let mut cells = Vec::new();
            for tc in tcs {
                let tcpr = wchild(tc, "tcPr");
                let span: usize = tcpr
                    .and_then(|t| wval(t, "gridSpan"))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .clamp(1, 64);
                let vmerge = tcpr
                    .and_then(|t| wchild(t, "vMerge"))
                    .map(|v| wattr(v, "val").unwrap_or("continue").to_owned());
                let hmerge = tcpr
                    .and_then(|t| wchild(t, "hMerge"))
                    .map(|v| wattr(v, "val").unwrap_or("continue").to_owned());
                let mut nodes: Vec<Node> = Vec::new();
                cell_blocks(tc, accept, &mut nodes);
                if hmerge.as_deref() == Some("continue") {
                    // Old-style horizontal merge: widen the previous cell.
                    if let Some(prev) = cells.last_mut() {
                        let prev: &mut Cell = prev;
                        prev.colspan += span;
                        col += span;
                        continue;
                    }
                }
                let merged = vmerge.as_deref() == Some("continue");
                if merged {
                    // Extend the cell above that starts at the same column.
                    let mut found = false;
                    for r in rows.iter_mut().rev() {
                        if let Some(c) = r.cells.iter_mut().find(|c| c.col == col && !c.merged) {
                            c.rowspan += 1;
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        cells.push(Cell { nodes, col, colspan: span, rowspan: 1, merged: false });
                        col += span;
                        continue;
                    }
                }
                cells.push(Cell { nodes, col, colspan: span, rowspan: 1, merged });
                col += span;
            }
            let _ = ri;
            rows.push(Row { cells, header });
        }
        // Rowspans count only rows below, so an extended cell above is fine; drop
        // rows that became empty.
        rows.retain(|r| !r.cells.is_empty());
        rows
    }

    fn equation_table(&mut self, row: &Row) -> Result<Option<String>> {
        let mut tex = None;
        let mut number = None;
        for cell in &row.cells {
            let text: String = cell
                .nodes
                .iter()
                .flat_map(|n| n.descendants())
                .filter(|t| is_w(*t, "t") && !t.ancestors().any(|a| a.tag_name().name() == "oMath"))
                .filter_map(|t| t.text())
                .collect();
            let has_math = cell.nodes.iter().any(|n| n.descendants().any(|d| d.tag_name().name() == "oMath"));
            if has_math {
                if tex.is_some() || !text.trim().is_empty() || cell.nodes.iter().any(|n| !is_w(*n, "p")) {
                    return Ok(None);
                }
                let math = cell
                    .nodes
                    .iter()
                    .flat_map(|n| n.descendants())
                    .find(|d| matches!(d.tag_name().name(), "oMathPara" | "oMath"));
                let math = math.map(|m| {
                    // Prefer the paragraph-level container.
                    m.ancestors().find(|a| a.tag_name().name() == "oMathPara").unwrap_or(m)
                });
                tex = math.and_then(super::omml::omml_to_tex);
                if tex.is_none() {
                    return Ok(None);
                }
            } else if let Some(n) = equation_number(&text) {
                if number.is_some() {
                    return Ok(None);
                }
                number = Some(n);
            } else if !text.trim().is_empty()
                || cell
                    .nodes
                    .iter()
                    .any(|n| n.descendants().any(|d| matches!(d.tag_name().name(), "drawing" | "pict")))
            {
                return Ok(None);
            }
        }
        let (Some(tex), Some(n)) = (tex, number) else { return Ok(None) };
        self.counts.equations += 1;
        let tex = if tex.contains("\\tag") { tex } else { format!("{tex} \\tag{{{n}}}") };
        Ok(Some(format!("$$\n{tex}\n$$")))
    }

    fn cell_markdown(&self, paras: &[Para], header: bool) -> String {
        let mut parts = Vec::new();
        for p in paras.iter().filter(|p| !p.line.is_blank()) {
            let mut segs = p.line.segs.clone();
            if header {
                for s in &mut segs {
                    s.fmt.bold = false;
                }
            }
            if p.is_code() {
                for s in &mut segs {
                    s.fmt.code = true;
                }
            }
            for s in &mut segs {
                if let Piece::Raw { md, .. } = &mut s.piece {
                    if let Some(inner) = md.strip_prefix("$$").and_then(|m| m.strip_suffix("$$")) {
                        *md = format!("${}$", inner.trim());
                    }
                    *md = md.replace('|', "\\|");
                }
            }
            parts.push(inline::render(&segs, Mode::Cell).replace('\n', " "));
        }
        parts.join("<br>")
    }

    fn gfm(&mut self, rows: &[Row], cells: &[Vec<Vec<Para>>], ncols: usize) -> String {
        let mut lines = Vec::new();
        let align: Vec<&str> = (0..ncols)
            .map(|k| {
                let jcs: Vec<&str> = cells
                    .iter()
                    .filter_map(|r| r.get(k))
                    .filter_map(|c| c.iter().find(|p| !p.line.is_blank()))
                    .map(|p| p.jc.as_deref().unwrap_or("left"))
                    .collect();
                let body: Vec<&str> = if jcs.len() > 1 { jcs[1..].to_vec() } else { jcs.clone() };
                if !body.is_empty() && body.iter().all(|j| *j == "center") {
                    ":-:"
                } else if !body.is_empty() && body.iter().all(|j| matches!(*j, "right" | "end")) {
                    "--:"
                } else {
                    "---"
                }
            })
            .collect();
        for (ri, row) in cells.iter().enumerate() {
            let header = ri == 0;
            let texts: Vec<String> = (0..ncols)
                .map(|k| row.get(k).map(|c| self.cell_markdown(c, header)).unwrap_or_default())
                .collect();
            lines.push(format!("| {} |", texts.join(" | ")));
            if ri == 0 {
                lines
                    .push(format!("|{}|", align.iter().map(|a| a.to_string()).collect::<Vec<_>>().join("|")));
            }
        }
        let _ = rows;
        lines.join("\n")
    }

    fn html(&mut self, rows: &[Row], cells: &mut [Vec<Vec<Para>>]) -> Result<String> {
        let mut s = String::from("<table>");
        let header_rows = rows.iter().take_while(|r| r.header).count().max(1);
        for (ri, row) in rows.iter().enumerate() {
            s.push_str("\n<tr>");
            let tag = if ri < header_rows { "th" } else { "td" };
            for (ci, cell) in row.cells.iter().enumerate() {
                if cell.merged {
                    continue;
                }
                s.push('<');
                s.push_str(tag);
                if cell.colspan > 1 {
                    s.push_str(&format!(" colspan=\"{}\"", cell.colspan));
                }
                if cell.rowspan > 1 {
                    s.push_str(&format!(" rowspan=\"{}\"", cell.rowspan));
                }
                let paras = std::mem::take(&mut cells[ri][ci]);
                if let Some(jc) = paras.iter().find(|p| !p.line.is_blank()).and_then(|p| p.jc.as_deref()) {
                    match jc {
                        "center" => s.push_str(" style=\"text-align: center\""),
                        "right" | "end" => s.push_str(" style=\"text-align: right\""),
                        _ => {}
                    }
                }
                s.push('>');
                let body = self.cell_html(&cell.nodes, paras)?;
                s.push_str(&body);
                s.push_str("</");
                s.push_str(tag);
                s.push('>');
            }
            s.push_str("</tr>");
        }
        s.push_str("\n</table>");
        Ok(s)
    }

    /// Cell content as single-line HTML (no blank lines inside the table block).
    fn cell_html(&mut self, nodes: &[Node], paras: Vec<Para>) -> Result<String> {
        let mut parts: Vec<String> = Vec::new();
        let mut paras = paras.into_iter();
        // Lists: stack of (ilvl, ordered).
        let mut lists: Vec<(u8, bool)> = Vec::new();
        let mut code: Vec<String> = Vec::new();
        let mut cur = String::new();
        let close_lists = |cur: &mut String, lists: &mut Vec<(u8, bool)>| {
            while let Some((_, ordered)) = lists.pop() {
                cur.push_str(if ordered { "</li></ol>" } else { "</li></ul>" });
            }
        };
        let flush_code = |cur: &mut String, code: &mut Vec<String>| {
            if !code.is_empty() {
                let body: Vec<String> = code
                    .drain(..)
                    .map(|l| if l.is_empty() { "&#x20;".into() } else { inline::html_escape(&l) })
                    .collect();
                cur.push_str("<pre><code>");
                cur.push_str(&body.join("\n"));
                cur.push_str("</code></pre>");
            }
        };
        for n in nodes {
            if is_w(*n, "tbl") {
                close_lists(&mut cur, &mut lists);
                flush_code(&mut cur, &mut code);
                if !cur.is_empty() {
                    parts.push(std::mem::take(&mut cur));
                }
                let inner = self.table(*n)?;
                let inner = if inner.trim_start().starts_with("<table>") {
                    inner.replace('\n', "")
                } else {
                    // A nested table that came out as GFM or text: keep it as HTML text.
                    inline::html_escape(&inner).replace('\n', "<br>")
                };
                parts.push(inner);
                continue;
            }
            if !is_w(*n, "p") {
                continue;
            }
            let Some(p) = paras.next() else { break };
            if p.line.is_blank() {
                continue;
            }
            if p.is_code() {
                close_lists(&mut cur, &mut lists);
                code.extend(p.line.code.split('\n').map(|l| l.trim_end().to_owned()));
                continue;
            }
            flush_code(&mut cur, &mut code);
            let mut text = inline::render_html(&p.line.segs);
            if let Some(checked) = p.line.checkbox {
                text = format!(
                    "<input type=\"checkbox\"{} disabled> {text}",
                    if checked { " checked" } else { "" }
                );
            }
            if let Role::Heading(_) = p.role {
                text = format!("<strong>{text}</strong>");
            }
            for f in &p.line.floating {
                text.push_str("<br>");
                text.push_str(&inline::html_escape(f.trim()).replace('\n', "<br>"));
            }
            match &p.num {
                Some((_, ilvl, level)) => {
                    let ordered = level.ordered();
                    while lists.last().is_some_and(|(l, _)| *l > *ilvl) {
                        let (_, o) = lists.pop().unwrap();
                        cur.push_str(if o { "</li></ol>" } else { "</li></ul>" });
                    }
                    if lists.last().is_some_and(|(l, o)| *l == *ilvl && *o == ordered) {
                        cur.push_str("</li><li>");
                    } else {
                        if lists.last().is_some_and(|(l, _)| *l == *ilvl) {
                            let (_, o) = lists.pop().unwrap();
                            cur.push_str(if o { "</li></ol>" } else { "</li></ul>" });
                        }
                        if ordered && level.start != 1 {
                            cur.push_str(&format!("<ol start=\"{}\"><li>", level.start));
                        } else {
                            cur.push_str(if ordered { "<ol><li>" } else { "<ul><li>" });
                        }
                        lists.push((*ilvl, ordered));
                    }
                    cur.push_str(&text);
                }
                None => {
                    close_lists(&mut cur, &mut lists);
                    if !cur.is_empty() {
                        parts.push(std::mem::take(&mut cur));
                    }
                    parts.push(text);
                }
            }
        }
        close_lists(&mut cur, &mut lists);
        flush_code(&mut cur, &mut code);
        if !cur.is_empty() {
            parts.push(cur);
        }
        Ok(parts.join("<br>"))
    }
}
