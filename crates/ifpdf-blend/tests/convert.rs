//! Conversion of the group's space: the link given by the caller is applied also at an equal number
//! of process channels — for a group `/CS [/ICCBased …]` CMYK in a CMYK parent and for the same
//! page group (measurement Z3, `iccP`, `pageP` in `crates/ifpdf-color/src/group/z3.tsv`).
//!

use ifpdf_blend::{
    Convert, Error, Ink, Layout, Mode, PageGroup, Params, Rect, Source, Stack, Work,
};

/// Marker conversion: every process channel v → 255 − v (the channel counts — as asked).
struct Invert {
    calls: usize,
}

impl Convert for Invert {
    fn convert(&mut self, from: u8, to: u8, src: &[u8], dst: &mut [u8]) {
        self.calls += 1;
        let (from, to) = (usize::from(from), usize::from(to));
        for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
            for (i, v) in d.iter_mut().enumerate() {
                *v = 255 - s.get(i).copied().unwrap_or(0);
            }
        }
    }
}

const CMYK: Layout = Layout {
    process: 4,
    spots: 0,
};

fn work() -> Work {
    Work::new(1 << 30, 1 << 40)
}

fn fill(stack: &mut Stack, ink: &[u8], work: &mut Work) {
    let src = Source {
        ink: Ink::Const(ink),
        alpha: 255,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    for y in 0..2 {
        stack.mark(y, 0, 2, &src, work).unwrap();
    }
}

fn group() -> Params {
    Params {
        isolated: true,
        knockout: false,
        alpha: 255,
        mode: Mode::Normal,
    }
}

/// An isolated CMYK group in a CMYK page: with conversion — the converted colour, without it — as
/// is.
#[test]
fn group_with_same_channels_is_converted_when_asked() {
    let page = Rect::new(0, 0, 2, 2);
    let ink = [10, 20, 30, 40];
    let mut out = Vec::new();
    for with in [false, true] {
        let mut w = work();
        let mut stack = Stack::new(page, CMYK, None, &mut w).unwrap();
        stack.push_group(page, group(), Some(CMYK), &mut w).unwrap();
        fill(&mut stack, &ink, &mut w);
        let mut inv = Invert { calls: 0 };
        let conv: Option<&mut dyn Convert> = if with { Some(&mut inv) } else { None };
        stack.pop_group(None, conv, &mut w).unwrap();
        let planes = stack.finish(None, &mut w).unwrap();
        out.push((planes.iter().map(|p| p[0]).collect::<Vec<_>>(), inv.calls));
    }
    assert_eq!(out[0], (vec![10, 20, 30, 40], 0));
    assert_eq!(out[1].0, vec![245, 235, 225, 215]);
    assert!(out[1].1 > 0);
}

/// A CMYK page group with its own profile: conversion at output, if given.
#[test]
fn cmyk_page_group_is_converted_when_asked() {
    let page = Rect::new(0, 0, 2, 2);
    let pg = Some(PageGroup {
        knockout: false,
        process: 4,
    });
    let mut out = Vec::new();
    for with in [false, true] {
        let mut w = work();
        let mut stack = Stack::new(page, CMYK, pg, &mut w).unwrap();
        fill(&mut stack, &[10, 20, 30, 40], &mut w);
        let mut inv = Invert { calls: 0 };
        let conv: Option<&mut dyn Convert> = if with { Some(&mut inv) } else { None };
        let planes = stack.finish(conv, &mut w).unwrap();
        out.push(planes.iter().map(|p| p[3]).collect::<Vec<_>>());
    }
    assert_eq!(out[0], vec![10, 20, 30, 40]);
    assert_eq!(out[1], vec![245, 235, 225, 215]);
}

/// A different number of channels without conversion — an order error, as before.
#[test]
fn different_channels_need_conversion() {
    let page = Rect::new(0, 0, 2, 2);
    let mut w = work();
    let mut stack = Stack::new(page, CMYK, None, &mut w).unwrap();
    let rgb = Layout {
        process: 3,
        spots: 0,
    };
    stack.push_group(page, group(), Some(rgb), &mut w).unwrap();
    fill(&mut stack, &[10, 20, 30], &mut w);
    assert!(matches!(
        stack.pop_group(None, None, &mut w),
        Err(Error::Order(_))
    ));
}
