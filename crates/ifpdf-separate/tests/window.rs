//! A window of the plates (W3). Where the crop cannot be met — the downscale and the 1-bit
//! outputs — a window is refused with `separate.ticket` before any file.

mod util;

use ifpdf_host::Resources;
use util::*;

/// A window with `downscale = 2`, with the 1-bit plates and with the diffused composite: each
/// `separate.ticket`, no file in the sink; the same options without the window write files.
#[test]
fn window_refusals() {
    let bytes = pdf(&[page("0 0 100 80", "0 0 0 1 k 10 10 50 50 re f")]);
    let window = Some(sep::Window {
        x: 3,
        y: 4,
        width: 20,
        height: 10,
    });
    let downscale = sep::Options {
        ppi: 72,
        downscale: 2,
        ..Default::default()
    };
    let plates = sep::Options {
        ppi: 72,
        composite: false,
        onebit: Some(sep::OneBit::Plates {
            compression: sep::OneBitCompression::None,
            screens: sep::Screens::new([72.0; 2]).unwrap(),
        }),
        ..Default::default()
    };
    let composite = sep::Options {
        ppi: 72,
        plates: false,
        onebit: Some(sep::OneBit::Composite {
            compression: sep::OneBitCompression::None,
            feature: false,
        }),
        ..Default::default()
    };
    for (name, options) in [
        ("downscale", downscale),
        ("1-bit plates", plates),
        ("1-bit composite", composite),
    ] {
        let whole = run(&engine(), options.clone(), &bytes);
        assert_eq!(error_code(&whole), None, "{name} without a window");
        assert!(!whole.outputs.is_empty(), "{name} without a window: files");
        let sink = Memory::default();
        let windowed = sep::Options { window, ..options };
        let refused = run_with(&engine(), &windowed, &bytes, &sink, Resources::default());
        assert_eq!(
            error_code(&refused).as_deref(),
            Some("separate.ticket"),
            "{name}: {}",
            error_text(&refused)
        );
        assert!(sink.files().is_empty(), "{name}: a file in the sink");
    }
}
