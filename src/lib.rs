//! mdpack: pack a Markdown document with its assets, or typeset it as DOCX.
//!
//! The crate is organised in layers. Both commands share the lower two:
//!
//! * [`markdown`] parses the source and reports the exact byte range of every
//!   image, link and HTML attribute that points at a file;
//! * [`assets`] turns those references into files on disk and gives them portable,
//!   collision-free names;
//! * [`pack`] rewrites the references in place and writes the zip archive;
//! * [`docx`] streams WordprocessingML, using [`math`] for LaTeX equations.

pub mod agent;
pub mod assets;
pub mod biblio;
pub mod build;
pub mod cli;
pub mod config;
pub mod course;
pub mod diag;
pub mod diagram;
pub mod docx;
pub mod error;
mod fonts;
pub mod fsutil;
pub mod markdown;
pub mod math;
pub mod ooxml;
pub mod pack;
#[cfg(feature = "pdf")]
pub mod pdf;
pub mod picture;
pub mod portable;
pub mod project;
pub mod template;
pub mod text;
pub mod wordread;
pub mod xref;

pub use error::{Error, Result};
