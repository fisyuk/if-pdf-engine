//! The end of a raster run by a signal: the binary removes its files and ends by the same signal,
//! as Ghostscript 10.08 does. The child starts with SIGINT and SIGTERM at their default action: a
//! background job of a non-interactive shell inherits SIGINT ignored, and the binary keeps an
//! inherited ignore. A child wait of 60 s turns a hang into a failure of the test.
//!
#![cfg(unix)]
#![allow(unsafe_code)]

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ifpdf-s174-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    dir
}

/// A one-page file of `content` with the media box `media`, the resources `resources` and the
/// streams `objects` (objects 5, 6, …, each `(dictionary keys, data)`).
fn pdf(media: &str, content: &[u8], resources: &str, objects: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let stream = |dict: &str, data: &[u8]| {
        let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let mut bodies = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Resources << {resources} >> \
             /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    bodies.extend(objects.iter().map(|(dict, data)| stream(dict, data)));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            bodies.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The engine with SIGINT and SIGTERM at their default action, its output folder and arguments.
fn start(args: &[&str]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ifpdf"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `signal` is async-signal-safe and runs between `fork` and `exec`.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            Ok(())
        });
    }
    command.spawn().unwrap()
}

fn kill(child: &Child, signal: &str) {
    let done = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status()
        .unwrap();
    assert!(done.success());
}

/// The exit status within 60 s, and when it came; a hang kills the child and fails.
fn wait(child: &mut Child) -> (std::process::ExitStatus, Instant) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return (status, Instant::now());
        }
        if Instant::now() > end {
            let _ = child.kill();
            panic!("watchdog: the engine did not end within 60 s");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// T6: SIGINT as soon as the first plate file appears.
#[test]
fn sigint_in_the_plate_write() {
    let dir = folder("t6");
    let side = 4000usize;
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let noise: Vec<u8> = (0..side * side * 4)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let input = dir.join("noise.pdf");
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8"
    );
    std::fs::write(
        &input,
        pdf(
            &format!("0 0 {side} {side}"),
            format!("q {side} 0 0 {side} 0 0 cm /Im Do Q").as_bytes(),
            "/XObject << /Im 5 0 R >>",
            &[(&dict, noise)],
        ),
    )
    .unwrap();
    let out = dir.join("out");
    let template = out.join("p%d.tif");
    let mut child = start(&[
        "-sDEVICE=tiffsep",
        "-sCompression=none",
        "-r72",
        "-o",
        template.to_str().unwrap(),
        input.to_str().unwrap(),
    ]);
    let end = Instant::now() + Duration::from_secs(60);
    while files(&out).is_empty() {
        if child.try_wait().unwrap().is_some() || Instant::now() > end {
            let _ = child.kill();
            panic!("the engine ended or hung before writing a file");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    kill(&child, "-INT");
    let (status, _) = wait(&mut child);
    assert_eq!(status.signal(), Some(libc::SIGINT), "{status:?}");
    assert_eq!(files(&out), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

/// T7: SIGTERM at 2 s of a proof render of the page `ops` (about 25 s in debug).
#[test]
fn sigterm_in_the_proof_render() {
    let dir = folder("t7");
    let input = dir.join("ops.pdf");
    std::fs::write(
        &input,
        pdf(
            "0 0 612 792",
            "/F Do\n".repeat(4096).as_bytes(),
            "/XObject << /F 5 0 R >>",
            &[(
                "/Type /XObject /Subtype /Form /BBox [0 0 612 792]",
                "q Q\n".repeat(8192).into_bytes(),
            )],
        ),
    )
    .unwrap();
    let out = dir.join("out");
    let target = out.join("p%d.png");
    let mut child = start(&[
        "-sDEVICE=png16m",
        "-difPDFProof",
        "-o",
        target.to_str().unwrap(),
        input.to_str().unwrap(),
    ]);
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the run ended before the signal"
    );
    let sent = Instant::now();
    kill(&child, "-TERM");
    let (status, done) = wait(&mut child);
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert_eq!(files(&out), Vec::<String>::new());
    let took = done.saturating_duration_since(sent);
    assert!(
        took <= Duration::from_secs(5),
        "ended {took:?} after the signal"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
