//! PAM CMYK 8 bit — the composite of device `pamcmyk32`.
//!
//! The format is Netpbm PAM (https://netpbm.sourceforge.net/doc/pam.html): the header as lines
//! `P7`, `WIDTH`, `HEIGHT`, `DEPTH 4`, `MAXVAL 255`, `TUPLTYPE CMYK`, `ENDHDR`, then the samples
//! row by row, C, M, Y, K per pixel, 255 is full ink. There is no comment line (in gs — the program
//! name): the output has no time and no program name (principle 5).

use std::io::{Seek, Write};

use crate::error::Error;
use crate::out::Out;

/// The header of a PAM CMYK 8 bits `w × h`.
pub fn pam_header(w: u32, h: u32) -> String {
    format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n")
}

/// A PAM file being written: the header is already written, the rows are in order.
pub(crate) struct PamFile<W> {
    out: Out<W>,
}

impl<W: Write + Seek> PamFile<W> {
    pub(crate) fn start(mut out: Out<W>, w: u32, h: u32) -> Result<Self, Error> {
        out.write(pam_header(w, h).as_bytes())?;
        Ok(PamFile { out })
    }

    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        self.out.write(data)
    }

    pub(crate) fn finish(self) -> Result<(W, u64), Error> {
        self.out.finish()
    }
}
