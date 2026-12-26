//! Header and description of an ICC output intent profile: own byte parsing, without `ifpdf-icc`
//! (that one pulls in the C build of lcms2). Sources: ICC.1:2022 §7.2 (header); ICC.1:2001-04 Table
//! 9 (bytes 84–127 of v2); the description is of [`ifpdf_model::icc`].
use ifpdf_model::icc::{HEADER, description, signature, u32_at};

/// The header fields and the description; `notes` are the texts of the `info.value` notes without a
/// place.
pub struct Header {
    pub version: Option<String>,
    pub class: Option<String>,
    pub space: Option<String>,
    pub pcs: Option<String>,
    pub id: Option<String>,
    pub description: Option<String>,
    pub notes: Vec<String>,
}

/// Parsing the header and the first `desc` tag; the length and SHA-256 are the caller's.
pub fn parse(bytes: &[u8]) -> Header {
    let mut header = Header {
        version: None,
        class: None,
        space: None,
        pcs: None,
        id: None,
        description: None,
        notes: Vec::new(),
    };
    let Some(head) = bytes.get(..HEADER) else {
        header.notes.push(format!(
            "profile is shorter than the ICC header ({} bytes)",
            bytes.len()
        ));
        return header;
    };
    if u32_at(head, 0).map(u64::from) != Some(bytes.len() as u64) {
        header
            .notes
            .push("size in the ICC header ≠ stream length".to_string());
    }
    if let Some(&[major, minor]) = head.get(8..10) {
        header.version = Some(format!("{major}.{}.{}", minor >> 4, minor & 0x0F));
    }
    header.class = head.get(12..16).map(signature);
    header.space = head.get(16..20).map(signature);
    header.pcs = head.get(20..24).map(signature);
    if head.get(36..40) != Some(b"acsp".as_slice()) {
        header
            .notes
            .push("no acsp signature (bytes 36–39)".to_string());
    }
    header.id = head
        .get(84..100)
        .filter(|id| id.iter().any(|&byte| byte != 0))
        .map(crate::text::hex);
    header.description = description(bytes, &mut header.notes);
    header
}
