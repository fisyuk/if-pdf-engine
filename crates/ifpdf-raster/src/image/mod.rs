//! Images: which device pixel takes which sample, the `/Mask` mask, the interpolation rectangle and
//! the reduction flag, the `/Interpolate` filter exactly as gs has it.
//!
//!
//!
//!
//! The input is the event matrix (`ctm.gs`), the sizes, the gs branch and the image kind.
//! The output is pixel spans with a sample number ([`Placement::row_spans`]) or the filter
//! output by columns and rows of the rectangle ([`Interpolation`], [`Filter`]). Colour and
//! plates belong to the caller.

mod filter;
mod interp;
mod place;
#[cfg(test)]
mod tests;

pub use filter::{
    Along, Axis, Depth, FRAC_ONE, Filter, FilterRules, FilterSpec, Taps, Target, blend,
};
pub use interp::{Interpolation, mask_upscale_on};
pub use place::{
    Branch, Context, Joint, Kind, Met, Orientation, Placement, PortraitPlan, RowPlan, Rules,
};
