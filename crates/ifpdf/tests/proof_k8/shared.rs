//! The two sides of K8, shared by `tests/proof_k8.rs` and the test over a corpus.

use std::path::Path;
use std::process::Command;

use crate::common::bin;
use gsref::recipe::{Annots, PageBox};
use gsref::side::Preview;
use gsref::{Device, Recipe};
use ifpdf_host::Resources;
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};
use ifpdf_preview::{FileOptions, PreviewOptions, check_input, preview};

/// The CLI PNG without its profile chunks: `sRGB` with intent 1 and `gAMA` 45455 (PNG 3rd ed.
/// §11.3.2.5), each once, cut out whole; `None` — not exactly these. The rest is the
/// `preview_file` PNG byte for byte.
pub fn without_srgb(png: &[u8]) -> Option<Vec<u8>> {
    let mut out = png.get(..8)?.to_vec();
    let mut found = Vec::new();
    let mut at = 8;
    while at < png.len() {
        let len = u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?) as usize;
        let end = at + 12 + len;
        let kind = png.get(at + 4..at + 8)?;
        let data = png.get(at + 8..at + 8 + len)?;
        match kind {
            b"sRGB" | b"gAMA" => found.push((kind.to_vec(), data.to_vec())),
            _ => out.extend_from_slice(png.get(at..end)?),
        }
        at = end;
    }
    let want = vec![
        (b"sRGB".to_vec(), vec![1]),
        (b"gAMA".to_vec(), 45_455u32.to_be_bytes().to_vec()),
    ];
    (found == want).then_some(out)
}

/// The resources that the CLI takes without `-dNumRenderingThreads`.
pub fn resources() -> Resources {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    Resources::for_machine(cores, ifpdf_host::physical_memory()).0
}

pub fn recipe(ppi: u32, page_box: PageBox, annots: Annots, aa: u8) -> Recipe {
    let mut r = Recipe::new(Device::Png16m, ppi);
    r.page_box = page_box;
    r.annots = annots;
    r.aa = aa;
    r
}

/// PNG of the API with the CLI proof's parameters: the `preview_file` parameters
/// `file` plus `render.bpc = true`, which the CLI proof path always sets, rendered by
/// [`preview`] and encoded as `preview_file` encodes PNG. `Err` is the code `preview_file`
/// gives for the same refusal.
pub fn api_bpc(input: &[u8], file: &FileOptions, resources: Resources) -> Result<Vec<u8>, String> {
    check_input(input).map_err(|e| e.code.into_owned())?;
    let doc = Document::open(Bytes::from(input.to_vec()), &Limits::default()).map_err(|e| {
        match e.kind {
            ErrorKind::Encrypted => "preview.encrypted",
            _ => "preview.open",
        }
        .to_owned()
    })?;
    let at = doc
        .page(file.page as usize)
        .ok_or_else(|| "preview.page".to_owned())?
        .map_err(|e| e.kind.code().to_owned())?;
    let mut render = ifpdf_render::Options::new(file.ppi);
    render.page_box = file.page_box;
    render.annotations = file.annotations;
    render.draft = file.draft;
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    render.bpc = true;
    let options = PreviewOptions {
        render,
        antialias: file.antialias,
        transparent: file.transparent,
        keep_faint: false,
        target: None,
    };
    let proof = preview(&doc, &at, &options).map_err(|e| e.code().to_owned())?;
    proof.png(file.ppi).map_err(|e| e.text)
}

/// The result of an engine call: a PNG or an error code (the last stderr line), and stderr.
pub struct Called {
    pub png: Result<Vec<u8>, String>,
    pub stderr: String,
}

/// A call by the side command; `device` replaces `-sDEVICE=png16m` (the same command otherwise).
pub fn call(input: &Path, page: u32, r: &Recipe, at: &Path, device: Option<&str>) -> Called {
    let _ = std::fs::remove_dir_all(at);
    std::fs::create_dir_all(at).unwrap();
    let mut command = Preview::command(&bin(), input, page, r, at).unwrap();
    if let Some(device) = device {
        let args: Vec<_> = command
            .get_args()
            .map(|a| match a.to_str() {
                Some("-sDEVICE=png16m") => format!("-sDEVICE={device}").into(),
                _ => a.to_owned(),
            })
            .collect();
        let mut again = Command::new(command.get_program());
        again
            .args(args)
            .current_dir(at)
            .env_remove("GS_OPTIONS")
            .env_remove("GS_DEVICE")
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(at.join("stdout")).unwrap())
            .stderr(std::fs::File::create(at.join("stderr")).unwrap());
        command = again;
    }
    let status = command.status().unwrap();
    let stderr = std::fs::read_to_string(at.join("stderr")).unwrap_or_default();
    let png = if status.success() {
        Ok(std::fs::read(at.join("p.png")).unwrap())
    } else {
        let code = stderr
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("Error: "))
            .and_then(|l| l.split_once(": "))
            .map_or("exit", |(code, _)| code);
        Err(code.to_owned())
    };
    Called { png, stderr }
}
