//! `mdpack capabilities --json`: what this build can do.

use serde_json::{Value, json};

/// Filled in as features land; the CLI prints it inside an envelope.
pub fn report() -> Value {
    json!({ "version": env!("CARGO_PKG_VERSION") })
}
