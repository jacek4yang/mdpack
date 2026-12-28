//! `mdpack diagram`: one diagram from stdin to SVG or PNG with a geometry report.

use crate::agent::Envelope;
use crate::agent::cli::{Args, Failure};

pub fn run(_: &Args) -> Result<Envelope, Failure> {
    Err(Failure::Usage("diagram is not ready yet".into()))
}
