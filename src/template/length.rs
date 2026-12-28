//! Typed lengths for templates: `12pt`, `4.5mm`, `1.2cm`, `0.5in`, `2em`, `20twip`
//! and the Chinese type size names (`小四`).

use serde::{Deserialize, Serialize};

/// A length as written, resolved to points when the font size is known.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LengthInput", into = "String")]
pub enum Length {
    Pt(f64),
    /// Multiples of the current font size.
    Em(f64),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LengthInput {
    Number(f64),
    Text(String),
}

impl TryFrom<LengthInput> for Length {
    type Error = String;

    fn try_from(v: LengthInput) -> Result<Self, String> {
        match v {
            LengthInput::Number(n) if n == 0.0 => Ok(Self::Pt(0.0)),
            LengthInput::Number(n) => Err(format!("length {n} needs a unit, for example \"{n}pt\"")),
            LengthInput::Text(t) => Self::parse(&t),
        }
    }
}

impl From<Length> for String {
    fn from(l: Length) -> String {
        match l {
            Length::Pt(p) => format!("{}pt", trim(p)),
            Length::Em(e) => format!("{}em", trim(e)),
        }
    }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Chinese type sizes in points (GB/T 148 convention used by Word).
pub const SIZE_NAMES: [(&str, f64); 16] = [
    ("初号", 42.0),
    ("小初", 36.0),
    ("一号", 26.0),
    ("小一", 24.0),
    ("二号", 22.0),
    ("小二", 18.0),
    ("三号", 16.0),
    ("小三", 15.0),
    ("四号", 14.0),
    ("小四", 12.0),
    ("五号", 10.5),
    ("小五", 9.0),
    ("六号", 7.5),
    ("小六", 6.5),
    ("七号", 5.5),
    ("八号", 5.0),
];

/// Largest absolute length accepted anywhere in a template (one A3 page width).
const MAX_PT: f64 = 1200.0;

impl Length {
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        if let Some((_, pt)) = SIZE_NAMES.iter().find(|(n, _)| *n == t) {
            return Ok(Self::Pt(*pt));
        }
        let split = t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len());
        let (number, unit) = t.split_at(split);
        let value: f64 = number
            .trim()
            .parse()
            .map_err(|_| format!("{text:?} is not a length such as \"12pt\", \"5mm\" or \"2em\""))?;
        if !value.is_finite() {
            return Err(format!("{text:?} is not finite"));
        }
        let pt = match unit.trim() {
            "pt" => value,
            "mm" => value * 72.0 / 25.4,
            "cm" => value * 72.0 / 2.54,
            "in" => value * 72.0,
            "twip" | "twips" => value / 20.0,
            "em" => {
                return if value.abs() <= 20.0 {
                    Ok(Self::Em(value))
                } else {
                    Err(format!("{text:?} is too large"))
                };
            }
            "" if value == 0.0 => 0.0,
            other => {
                return Err(format!("unknown unit {other:?} in {text:?}; use pt, mm, cm, in, twip or em"));
            }
        };
        if pt.abs() > MAX_PT {
            return Err(format!("{text:?} is larger than {MAX_PT} pt"));
        }
        Ok(Self::Pt(pt))
    }

    /// Points, with `em` resolved against `font_size`.
    pub fn pt(self, font_size: f64) -> f64 {
        match self {
            Self::Pt(p) => p,
            Self::Em(e) => e * font_size,
        }
    }

    /// Twentieths of a point, Word's unit for spacing and indents.
    pub fn twips(self, font_size: f64) -> i64 {
        (self.pt(font_size) * 20.0).round() as i64
    }
}

/// Millimetres, rounded for reports.
pub fn pt_to_mm(pt: f64) -> f64 {
    (pt * 25.4 / 72.0 * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_convert_to_points() {
        assert_eq!(Length::parse("12pt").unwrap(), Length::Pt(12.0));
        assert!((Length::parse("25.4mm").unwrap().pt(12.0) - 72.0).abs() < 1e-9);
        assert_eq!(Length::parse("小四").unwrap(), Length::Pt(12.0));
        assert_eq!(Length::parse("2em").unwrap().pt(10.5), 21.0);
        assert_eq!(Length::parse("240twip").unwrap(), Length::Pt(12.0));
        assert_eq!(Length::parse("6pt").unwrap().twips(12.0), 120);
        for bad in ["12", "12px", "pt", "1e9pt", "NaNpt", "99em"] {
            assert!(Length::parse(bad).is_err(), "{bad}");
        }
    }
}
