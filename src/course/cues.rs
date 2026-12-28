//! A recording plan: timed cues, an optional finished video and an optional
//! camera rectangle that slide proofs should keep clear.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The plan file as written (`recording/cues.toml`).
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plan {
    /// The finished recording, relative to the project.
    pub video: Option<String>,
    pub camera: Option<Camera>,
    #[serde(rename = "cue")]
    pub cues: Vec<CueInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueInput {
    pub start: toml::Value,
    pub end: toml::Value,
    #[serde(default)]
    pub title: String,
    /// PDF pages shown during this cue, for the camera check.
    #[serde(default)]
    pub pages: Vec<usize>,
}

/// Where the presenter's camera covers the slide. Fractions of the page by
/// default (`unit = "fraction"`), or points from the top-left (`unit = "pt"`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default = "fraction")]
    pub unit: String,
}

fn fraction() -> String {
    "fraction".into()
}

impl Camera {
    /// The rectangle in points on a page of this size: [x0, y0, x1, y1].
    pub fn on_page(&self, w: f64, h: f64) -> [f64; 4] {
        if self.unit == "pt" {
            [self.x, self.y, self.x + self.width, self.y + self.height]
        } else {
            [self.x * w, self.y * h, (self.x + self.width) * w, (self.y + self.height) * h]
        }
    }

    pub fn problems(&self) -> Option<String> {
        let vals = [self.x, self.y, self.width, self.height];
        if vals.iter().any(|v| !v.is_finite() || *v < 0.0) || self.width == 0.0 || self.height == 0.0 {
            return Some("camera x, y, width and height must be non-negative and the size non-zero".into());
        }
        match self.unit.as_str() {
            "fraction" if self.x + self.width > 1.0 || self.y + self.height > 1.0 => {
                Some("a camera rectangle in fractions must lie within 0..1".into())
            }
            "fraction" | "pt" => None,
            u => Some(format!("camera unit {u:?} is not \"fraction\" or \"pt\"")),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Cue {
    pub index: usize,
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub pages: Vec<usize>,
}

/// `75`, `75.5`, `1:15`, `1:15.5`, `0:01:15` to milliseconds, exactly.
pub fn parse_time(v: &toml::Value) -> Result<u64, String> {
    match v {
        toml::Value::Integer(i) if *i >= 0 => Ok(*i as u64 * 1000),
        toml::Value::Float(f) if *f >= 0.0 && f.is_finite() => {
            let ms = f * 1000.0;
            if (ms - ms.round()).abs() > 1e-6 {
                return Err(format!("{f} has more than millisecond precision; write it as a string"));
            }
            Ok(ms.round() as u64)
        }
        toml::Value::String(s) => parse_clock(s),
        other => Err(format!("{other:?} is not a time; use seconds or \"m:ss\"")),
    }
}

fn parse_clock(s: &str) -> Result<u64, String> {
    let bad = || format!("{s:?} is not a time; use seconds or \"m:ss\" (\"1:05\", \"0:01:05.5\")");
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Err(bad());
    }
    let (secs, whole) = parts.split_last().ok_or_else(bad)?;
    let (int, frac) = secs.split_once('.').unwrap_or((secs, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    if frac.len() > 3 {
        return Err(format!("{s:?} has more than millisecond precision"));
    }
    let mut ms: u64 = int.parse::<u64>().map_err(|_| bad())? * 1000;
    if !frac.is_empty() {
        ms += frac.parse::<u64>().map_err(|_| bad())? * 10u64.pow(3 - frac.len() as u32);
    }
    if !whole.is_empty() && int.parse::<u64>().unwrap_or(60) >= 60 {
        return Err(format!("{s:?}: seconds must be below 60 after a colon"));
    }
    let mut scale = 60_000;
    for p in whole.iter().rev() {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        ms += p.parse::<u64>().map_err(|_| bad())? * scale;
        scale *= 60;
    }
    Ok(ms)
}

pub fn seconds(ms: u64) -> Value {
    if ms.is_multiple_of(1000) { json!(ms / 1000) } else { json!(ms as f64 / 1000.0) }
}

pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let frac = ms % 1000;
    let base = format!("{}:{:02}", s / 60, s % 60);
    if frac == 0 { base } else { format!("{base}.{frac:03}") }
}

/// The cue timeline: totals, gaps and overlaps.
#[derive(Debug, Serialize)]
pub struct Timeline {
    pub cues: Vec<Cue>,
    pub spoken_ms: u64,
    pub final_ms: u64,
    pub gaps: Vec<(u64, u64)>,
    pub overlaps: Vec<(usize, usize, u64)>,
}

pub fn timeline(cues: Vec<Cue>) -> Timeline {
    let mut sorted = cues.clone();
    sorted.sort_by_key(|c| (c.start_ms, c.end_ms));
    let mut gaps = Vec::new();
    let mut overlaps = Vec::new();
    let mut reach = 0u64;
    let mut reach_cue: Option<usize> = None;
    let mut spoken = 0u64;
    for c in &sorted {
        if c.start_ms > reach {
            gaps.push((reach, c.start_ms));
            spoken += c.end_ms - c.start_ms;
        } else {
            if c.start_ms < reach
                && let Some(prev) = reach_cue
            {
                overlaps.push((prev, c.index, reach.min(c.end_ms) - c.start_ms));
            }
            spoken += c.end_ms.saturating_sub(reach);
        }
        if c.end_ms > reach {
            reach = c.end_ms;
            reach_cue = Some(c.index);
        }
    }
    Timeline { cues, spoken_ms: spoken, final_ms: reach, gaps, overlaps }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(i: usize, a: u64, b: u64) -> Cue {
        Cue { index: i, title: String::new(), start_ms: a * 1000, end_ms: b * 1000, pages: vec![] }
    }

    #[test]
    fn times() {
        let t = |s: &str| parse_clock(s);
        assert_eq!(t("2:39"), Ok(159_000));
        assert_eq!(t("0:02:39.5"), Ok(159_500));
        assert_eq!(t("75.25"), Ok(75_250));
        assert!(t("1:75").is_err());
        assert!(t("1:5x").is_err());
        assert!(t("1.0001").is_err());
        assert_eq!(parse_time(&toml::Value::Integer(180)), Ok(180_000));
        assert_eq!(parse_time(&toml::Value::Float(12.5)), Ok(12_500));
    }

    #[test]
    fn gaps_and_overlaps() {
        let t = timeline(vec![cue(1, 0, 20), cue(2, 25, 60), cue(3, 55, 90)]);
        assert_eq!(t.final_ms, 90_000);
        assert_eq!(t.gaps, vec![(20_000, 25_000)]);
        assert_eq!(t.overlaps, vec![(2, 3, 5_000)]);
        assert_eq!(t.spoken_ms, 85_000);
        assert_eq!(clock(159_000), "2:39");
    }
}
