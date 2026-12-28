//! `query`, `patch`, `diff`, `validate` on Word packages.

use crate::agent::Envelope;
use crate::agent::cli::{Args, Failure};

type Res = Result<Envelope, Failure>;

pub fn query(_: &Args) -> Res {
    Err(Failure::Usage("query is not ready yet".into()))
}
pub fn patch(_: &Args) -> Res {
    Err(Failure::Usage("patch is not ready yet".into()))
}
pub fn diff(_: &Args) -> Res {
    Err(Failure::Usage("diff is not ready yet".into()))
}
pub fn validate(_: &Args) -> Res {
    Err(Failure::Usage("validate is not ready yet".into()))
}
