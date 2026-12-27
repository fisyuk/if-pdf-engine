//! One component decoded alone.

use std::fs;

use super::{decode_fixture, fixtures};
use crate::{ErrorKind, Limits, decode_component, read_header, stands_alone};

/// The fourth component alone is that plane of the whole decode, whose first three go through the
/// component transform: of integers in tiles, and of floats, which other code finishes. Catches a
/// wrong component index and a plane left half transformed.
#[test]
fn a_component_alone_is_its_plane_of_the_whole_decode() {
    for name in ["rgba_rct_tiles.jp2", "rgba_ict.jp2"] {
        let data = fs::read(fixtures().join("component").join(name)).unwrap();
        let header = read_header(&data, &Limits::default()).unwrap();
        assert_eq!(header.tiled, name == "rgba_rct_tiles.jp2");
        let whole = decode_fixture(&data, false).unwrap();
        assert_ne!(whole.planes[3], whole.planes[0], "{name}");
        let alone = decode_component(&data, &Limits::default(), 3, |view| {
            assert_eq!(view.header.components, whole.header.components[3..]);
            view.planes.concat()
        });
        assert_eq!(alone.unwrap(), whole.planes[3], "{name}");
        // A component of the transform is not given alone.
        assert!(!stands_alone(&header, 0));
        let error = decode_component(&data, &Limits::default(), 0, |_| ()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage);
    }
}
