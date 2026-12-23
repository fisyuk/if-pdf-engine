//! Rules without gs on internal functions: programs and FontMatrix, the map, AGL, encodings, the
//! threshold and the decomposition.

#[path = "../../../ifpdf-render/tests/text/bombfonts.rs"]
mod bombfonts;
mod programs;
mod tables;

use std::path::PathBuf;
use std::sync::Arc;

use ifpdf_freetype::{Face, Library, Limits};

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn library() -> Library {
    Library::new(&Limits::default()).unwrap()
}

pub(crate) fn face<'l>(lib: &'l Library, bytes: &[u8]) -> Face<'l> {
    Face::new(lib, Arc::from(bytes)).unwrap()
}
