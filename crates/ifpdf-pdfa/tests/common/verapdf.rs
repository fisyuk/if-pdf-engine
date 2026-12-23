//! veraPDF for the tests and the stand (`examples/pdfa_stand.rs` includes this file through
//! `#[path]`, without a copy): one way to set the time zone of the veraPDF process.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ifpdf_conform::testing::verapdf::VeraPdf;

/// veraPDF with the UTC process time zone (`TZ` and `-Duser.timezone`): veraPDF reads a date
/// without a zone in the JVM zone, and the verdict of 6.7.3 would depend on the machine. UTC is the
/// only zone the standard gives to a date without a zone (ISO 32000-1 and -2, 7.9.4: 'shall be
/// considered to be GMT'); `-Duser.timezone` goes last, over an outer `JAVA_TOOL_OPTIONS`. The
/// wrapper is a script in folder `root`; the veraPDF build is checked by `VeraPdf::find` against
/// the real script — once per process, the wrapper does not repeat it.
///
///
/// The wrapper is written once per process and folder: to a temporary name, made executable, then
/// renamed. Tests call this from parallel threads; rewriting a script that another thread executes,
/// or that a child forked between its `fork` and `exec` still holds open for writing, fails on
/// Linux with `ETXTBSY` (Linux CI of bundle 22). The rest of that race — the first write — is
/// retried by `VeraPdf::validate`. A wrapper whose folder a test has removed is written again.
pub fn verapdf_utc(root: &Path) -> Option<VeraPdf> {
    VeraPdf::find()?;
    let script = std::env::var_os("PDFE_VERAPDF")?;
    let script = script.to_str().expect("PDFE_VERAPDF — UTF-8");
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let wrapper = if cfg!(windows) {
        assert!(!script.contains('"'), "PDFE_VERAPDF with a quote");
        let wrapper = root.join("verapdf-utc.cmd");
        let text = format!(
            "@echo off\r\nset TZ=UTC\r\nset \"JAVA_TOOL_OPTIONS=%JAVA_TOOL_OPTIONS% -Duser.timezone=UTC\"\r\ncall \"{script}\" %*\r\nexit /b %ERRORLEVEL%\r\n"
        );
        write_once(&mut written, root, &wrapper, &text);
        wrapper
    } else {
        assert!(!script.contains('\''), "PDFE_VERAPDF with an apostrophe");
        let wrapper = root.join("verapdf-utc.sh");
        let text = format!(
            "#!/bin/sh\nTZ=UTC\nJAVA_TOOL_OPTIONS=\"$JAVA_TOOL_OPTIONS -Duser.timezone=UTC\"\nexport TZ JAVA_TOOL_OPTIONS\nexec '{script}' \"$@\"\n"
        );
        write_once(&mut written, root, &wrapper, &text);
        wrapper
    };
    drop(written);
    VeraPdf::locate(
        Some(wrapper.into_os_string()),
        std::env::var_os("PDFE_VERAPDF_REQUIRED"),
    )
}

/// Wrappers written by this process.
static WRITTEN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Write `text` to `wrapper` in `root` unless this process already did and the file is still
/// there: a temporary name first, permissions, then `rename`, so no caller sees a partial or
/// non-executable wrapper and no executed wrapper is ever opened for writing.
fn write_once(written: &mut BTreeSet<PathBuf>, root: &Path, wrapper: &Path, text: &str) {
    if written.contains(wrapper) && wrapper.is_file() {
        return;
    }
    std::fs::create_dir_all(root).expect("folder");
    let temporary = root.join(format!(".verapdf-utc-{}.tmp", std::process::id()));
    std::fs::write(&temporary, text).expect("wrapper");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
            .expect("permissions of the wrapper");
    }
    std::fs::rename(&temporary, wrapper).expect("wrapper");
    written.insert(wrapper.to_path_buf());
}
