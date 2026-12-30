//! Spools of the tests: the pieces of every output are kept, and a test may refuse one.
//!
use std::io::Result;
use std::sync::{Arc, Mutex, PoisonError};

use crate::bytes::Bytes;
use crate::write::{Spool, Spools};

/// Called before a piece is taken: the output and the piece in it, both from 1.
type Gate = Arc<dyn Fn(usize, usize) -> Result<()> + Send + Sync>;

/// Keeps the pieces of every output.
#[derive(Clone)]
pub struct Kept {
    outputs: Arc<Mutex<Vec<Vec<Vec<u8>>>>>,
    gate: Gate,
}

impl Default for Kept {
    fn default() -> Self {
        Self::gated(|_, _| Ok(()))
    }
}

impl Kept {
    /// A piece is taken where `gate`, given the output and the piece from 1, allows it.
    pub fn gated(gate: impl Fn(usize, usize) -> Result<()> + Send + Sync + 'static) -> Self {
        Self {
            outputs: Arc::default(),
            gate: Arc::new(gate),
        }
    }

    /// The pieces offered, by output; the refused ones are among them.
    pub fn outputs(&self) -> Vec<Vec<Vec<u8>>> {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Spools for Kept {
    fn create(&self) -> Result<Box<dyn Spool>> {
        let mut outputs = self.outputs.lock().unwrap_or_else(PoisonError::into_inner);
        outputs.push(Vec::new());
        Ok(Box::new(One {
            kept: self.clone(),
            number: outputs.len(),
        }))
    }
}

struct One {
    kept: Kept,
    number: usize,
}

impl One {
    fn pieces<T>(&self, with: impl FnOnce(&mut Vec<Vec<u8>>) -> T) -> Result<T> {
        let mut outputs = self
            .kept
            .outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pieces = outputs
            .get_mut(self.number - 1)
            .ok_or_else(|| std::io::Error::other("no such output"))?;
        Ok(with(pieces))
    }
}

impl Spool for One {
    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        let piece = self.pieces(|pieces| {
            pieces.push(bytes.to_vec());
            pieces.len()
        })?;
        (self.kept.gate)(self.number, piece)
    }

    fn finish(&mut self) -> Result<Bytes> {
        self.pieces(|pieces| Bytes::from(pieces.concat()))
    }
}
