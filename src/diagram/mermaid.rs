//! Mermaid through `merman`, in the look of a printed paper.

use std::time::Duration;

use merman::svg::{LayoutAdaptation, SvgPipeline, TextStyle};
use merman::theme::{Appearance, ThemeCompiler, ThemePrecedence, ThemeSelection};
use merman::{OperationControl, RenderError, Renderer};

use crate::config::Config;
use crate::picture::{self, Picture};
use crate::text::char_width;

/// More than any sensible diagram needs, short enough for a hostile one.
const TIME_LIMIT: Duration = Duration::from_secs(10);
/// Labels in CSS pixels: 10.5 pt, a little smaller than the body text.
const FONT_SIZE: f64 = 14.0;
/// Below this share of its natural size a drawing's text gets hard to read (6.5 pt).
const MIN_SCALE: f64 = 0.62;
/// Layout recurses into nested groups; the main thread's stack is small on Windows.
const STACK: usize = 32 * 1024 * 1024;

type Failure = (String, Option<usize>);

/// The drawing and the SVG markup it was made from, with Merman's element data.
pub(super) fn draw_markup(source: &str, cfg: &Config) -> Result<(Picture, String), Failure> {
    let renderer = renderer(cfg)?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(scope, || render(&renderer, source, cfg))
            .map_err(|e| (e.to_string(), None))?
            .join()
            .unwrap_or_else(|_| Err(("the diagram could not be laid out".into(), None)))
    })
}

fn render(renderer: &Renderer, source: &str, cfg: &Config) -> Result<(Picture, String), Failure> {
    let text_width = f64::from(cfg.text_width()) / 15.0 * f64::from(cfg.figure.max_width);
    let svg = |adaptation| {
        let mut request = renderer.default_svg_request();
        request.layout.container_width = text_width;
        request.layout = request.layout.with_adaptation_if_supported(adaptation);
        let control = OperationControl::new().with_deadline(TIME_LIMIT);
        renderer.render_svg_with(source, request, control).map(|out| out.svg().to_owned())
    };
    let draw = |markup: String| {
        picture::from_svg(markup.as_bytes(), None).map(|p| (p, markup)).map_err(|e| (e, None))
    };

    let draw = |markup: String| draw(super::geometry::contain_labels(&markup).unwrap_or(markup));
    let natural = draw(svg(LayoutAdaptation::None).map_err(|e| failure(&e, source))?)?;
    let width = |p: &Picture| f64::from(p.width) / 0.75;
    if width(&natural.0) * MIN_SCALE <= text_width {
        return Ok(natural);
    }
    // Too wide to stay legible: let the layout fold what it can.
    match svg(LayoutAdaptation::FitWidth).map(draw) {
        Ok(Ok(folded)) if folded.0.width < natural.0.width => Ok(folded),
        _ => Ok(natural),
    }
}

fn renderer(cfg: &Config) -> Result<Renderer, Failure> {
    let internal = |e: &dyn std::fmt::Display| (format!("diagram theme: {e}"), None);
    let theme = ThemeCompiler::new()
        .compile_json(theme(cfg).as_bytes(), Some(Appearance::Light))
        .map_err(|e| internal(&e))?;
    Renderer::builder()
        // A theme chosen in the diagram itself wins.
        .with_native_theme(ThemeSelection::compiled(theme).with_precedence(ThemePrecedence::Source))
        .with_line_width_measurer(|text, style| Some(line_width(text, style)))
        .with_svg_pipeline(SvgPipeline::resvg_safe())
        .build()
        .map_err(|e| internal(&e))
}

/// Merman's monochrome publication theme with the fonts of the document.
fn theme(cfg: &Config) -> String {
    let fonts = [
        &*cfg.font.latin,
        "Times New Roman",
        "Liberation Serif",
        &*cfg.font.body,
        "SimSun",
        "Songti SC",
        "Noto Serif CJK SC",
        "serif",
    ];
    let mut quoted: Vec<String> = Vec::new();
    for font in fonts {
        let font = format!("\"{}\"", font.replace(['"', '\\'], ""));
        // Merman takes at most eight different fonts.
        if quoted.len() < 8 && !quoted.contains(&font) {
            quoted.push(font);
        }
    }
    format!(
        r##"{{
  "schema_version": 2,
  "extends": "monograph",
  "typography": {{
    "serif": [{}],
    "body_family": "serif", "title_family": "serif",
    "base_size_px": {FONT_SIZE}, "title_weight": 700, "label_weight": 400
  }},
  "form": {{ "density": "compact", "radius": 0, "container_radius": 0, "stroke_width": 1, "connector_width": 1 }}
}}"##,
        quoted.join(", ")
    )
}

/// Advance width as `resvg` will set it: Times New Roman and full-width Chinese.
fn line_width(text: &str, style: &TextStyle) -> f64 {
    let bold =
        style.font_weight.as_deref().is_some_and(|w| matches!(w, "bold" | "bolder" | "600" | "700" | "800"));
    let em: f32 =
        text.chars().map(|c| char_width(c, false) * if bold && c.is_ascii() { 1.07 } else { 1.0 }).sum();
    f64::from(em) * style.font_size * 1.12
}

fn failure(error: &RenderError, source: &str) -> Failure {
    let line = match error {
        RenderError::Parse(d) => d
            .terminal_diagnostic_details()
            .span
            .map(|span| 1 + source.as_bytes().iter().take(span.start).filter(|b| **b == b'\n').count()),
        _ => None,
    };
    let message = match error {
        RenderError::NoDiagram => "unknown diagram type".to_owned(),
        RenderError::Cancelled(_) => "the layout took too long".to_owned(),
        other => other.to_string(),
    };
    // Parser messages may quote the source over several lines.
    let first = message.lines().find(|l| !l.trim().is_empty()).unwrap_or("cannot be drawn").trim();
    (first.chars().take(160).collect(), line)
}
