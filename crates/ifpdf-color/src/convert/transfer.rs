//! The `/TR` table of a soft mask: the common parsing of the key and of a table of 256 nodes (8
//! bits, brief S1-20, R8; `research/27` §8.4) and of 257 nodes (16 bits, brief S1-30, R2; §19.9).

use std::sync::Arc;

use ifpdf_content::Src;
use ifpdf_model::{Object, Value};

use super::Converter;
use crate::Error;
use crate::function::Function;

/// What `/TR` sets after parsing.
enum Transfer {
    /// No key, `/Identity` or a key that gs ignores.
    Identity,
    /// A function 1 → 1.
    Function(Arc<Function>),
}

impl Converter<'_> {
    /// The `/TR` table of a soft mask (brief S1-20, R8; `research/27` §8.4): `T[i] =
    /// ⌊255·f(f32(i/255)) + ½⌋`, i = 0…255. No key or `/Identity` is the identity; another name, a
    /// non-function, or a function that is not 1 → 1 is the identity with a warning (`pdf.content`,
    /// as gs does: the key is ignored). An evaluation error is a gs complaint (`pdf.gs_repair`, R11
    /// of S1-15): `Ok(None)` means the mask is not built. The 256 evaluations go into the
    /// `function_ops` count.
    pub fn transfer(&mut self, transfer: Option<&Value>) -> Result<Option<[u8; 256]>, Error> {
        let mut table = [0u8; 256];
        for (i, v) in table.iter_mut().enumerate() {
            *v = i as u8;
        }
        let Transfer::Function(function) = self.transfer_function(transfer)? else {
            return Ok(Some(table));
        };
        for (i, v) in table.iter_mut().enumerate() {
            let Some(y) = self.transfer_at(&function, i as f32 / 255.0)? else {
                return Ok(None);
            };
            *v = (f64::from(255.0f32 * y) + 0.5).floor().clamp(0.0, 255.0) as u8;
        }
        Ok(Some(table))
    }

    /// The `/TR` table of a soft mask of the 16-bit compositor (brief S1-30, R2; `research/27`
    /// §19.9): 257 nodes, `T[i] = ⌊f32(65535·f32(f(f32(i/256)))) + ½⌋`, i = 0…255, `T[256]` from
    /// f(1). The identity is the same formula with f(x) = x (μ(65535) = 65534 after interpolation).
    /// The key parse, the warnings and the complaint are as for [`Converter::transfer`]; the 257
    /// evaluations go into the `function_ops` count.
    pub fn transfer16(&mut self, transfer: Option<&Value>) -> Result<Option<[u16; 257]>, Error> {
        let node = |i: usize| if i == 256 { 1.0 } else { i as f32 / 256.0 };
        let level = |y: f32| {
            (f64::from(65535.0f32 * y) + 0.5)
                .floor()
                .clamp(0.0, 65535.0) as u16
        };
        let mut table = [0u16; 257];
        let function = match self.transfer_function(transfer)? {
            Transfer::Identity => {
                for (i, v) in table.iter_mut().enumerate() {
                    *v = level(node(i));
                }
                return Ok(Some(table));
            }
            Transfer::Function(function) => function,
        };
        for (i, v) in table.iter_mut().enumerate() {
            let Some(y) = self.transfer_at(&function, node(i))? else {
                return Ok(None);
            };
            *v = level(y);
        }
        Ok(Some(table))
    }

    /// The parse of the `/TR` key: the identity (with a warning if the key is ignored) or a 1 → 1
    /// function.
    fn transfer_function(&mut self, transfer: Option<&Value>) -> Result<Transfer, Error> {
        let Some(value) = transfer else {
            return Ok(Transfer::Identity);
        };
        let resolved = match value.object() {
            Some(Object::Ref(id)) => self.document()?.value(*id).map_err(Error::Pdf)?,
            _ => Some(value.clone()),
        };
        let Some(resolved) = resolved else {
            self.note(
                "pdf.content",
                "soft mask /TR: reference to a missing object: identity",
            );
            return Ok(Transfer::Identity);
        };
        if let Some(Object::Name(name)) = resolved.object() {
            if name.as_bytes() != b"Identity" {
                self.note(
                    "pdf.content",
                    "soft mask /TR: name is not /Identity: identity",
                );
            }
            return Ok(Transfer::Identity);
        }
        match self.function(&Src::Value(resolved))? {
            Ok(function) if function.inputs() == 1 && function.outputs() == 1 => {
                Ok(Transfer::Function(function))
            }
            _ => {
                self.note(
                    "pdf.content",
                    "soft mask /TR: not a 1 → 1 function: identity",
                );
                Ok(Transfer::Identity)
            }
        }
    }

    /// f(x) of the `/TR` function; `None` is an evaluation error (the gs complaint is recorded).
    fn transfer_at(&mut self, function: &Function, x: f32) -> Result<Option<f32>, Error> {
        let mut out = [0f32; 1];
        if let Err(fault) = self.eval_function(function, &[x], &mut out)? {
            self.refuse(&format!(
                "error evaluating the soft mask /TR: {}",
                fault.name()
            ));
            return Ok(None);
        }
        Ok(Some(out[0]))
    }
}
