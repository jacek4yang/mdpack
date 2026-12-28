//! Course submission checks.

use serde_json::Value;

use crate::agent::cli::{Args, Failure};
use crate::agent::{Diagnostic, Envelope};
use crate::build::Prepared;

pub fn run(_: &Args) -> Result<Envelope, Failure> {
    Err(Failure::Usage("course is not ready yet".into()))
}

pub fn project_checks(_: &Prepared) -> Option<(Value, Vec<Diagnostic>)> {
    None
}
