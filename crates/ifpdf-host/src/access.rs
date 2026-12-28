//! Which files an input may read, and the one gate every such file is opened through: the permits
//! of the gs keys `--permit-file-read` and `--permit-file-all` ([`Permit`]), an open under them
//! ([`open_permitted`]) and one with no path check ([`open_regular`]). The rules follow
//! Ghostscript 10.08 as measured, but for a link that leads out of a permitted folder, which gs
//! reads.
//!

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::name::is_device_name;

/// Paths an input may read. Every form permits a path by its text, without a look at the file
/// system: the folder counts as given and by its real path, taken once when the permit is made.
/// On Windows components are compared without ASCII case, and a verbatim prefix equals the plain
/// one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permit {
    /// The folder before the first star, absolute.
    folder: PathBuf,
    /// Its real path ([`crate::real_folder`]).
    real: Option<PathBuf>,
    form: Form,
}

/// What a permit takes below its folder. A name of a list is a pattern: a star in it is any run of
/// characters.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Form {
    /// Every path: `*` alone.
    Every,
    /// One file, a star in its name a plain character.
    File(OsString),
    /// A file at these names.
    At(Vec<String>),
    /// The files directly in the folder at these names.
    In(Vec<String>),
    /// Every path that begins with these names, at any depth.
    Below(Vec<String>),
}

/// Why a file is not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessError {
    /// No permit names the path, or its real path lies outside what the permit names.
    NotPermitted,
    /// No file at the path.
    Missing,
    /// The system refuses the look or the open, with the kind of its error.
    NoAccess(ErrorKind),
    /// A folder, a FIFO, a device, a socket; on Windows also a device name in the path.
    NotFile,
    /// The system gives no real path of the opened file.
    RealPathUnknown,
}

impl From<std::io::Error> for AccessError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => AccessError::Missing,
            kind => AccessError::NoAccess(kind),
        }
    }
}

impl Permit {
    /// The permits of one value of `--permit-file-read` or `--permit-file-all`: a list split at
    /// ":" (on Windows ";"), empty items dropped, each item made absolute from the absolute folder
    /// `cwd`, its `.` and `..` taken out as text. `<d>/f` permits this file, `<d>/` the files
    /// directly in the folder; a star as the last character every path that begins with the text
    /// before it, at any depth; any other star is a run of characters without a separator; `*`
    /// alone permits every path. Every other character stands for itself.
    pub fn list(value: &str, cwd: &Path) -> Vec<Permit> {
        let separator = if cfg!(windows) { ';' } else { ':' };
        value
            .split(separator)
            .filter(|item| !item.is_empty())
            .filter_map(|item| Permit::item(item, cwd))
            .collect()
    }

    fn item(item: &str, cwd: &Path) -> Option<Permit> {
        if item == "*" {
            return Some(Permit {
                folder: PathBuf::new(),
                real: None,
                form: Form::Every,
            });
        }
        let parts = || Path::new(item).components();
        // The names of the item stay apart from `cwd`, where a star is a plain character.
        let start: PathBuf = parts()
            .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
            .collect();
        let mut folder = plain_path(&cwd.join(start));
        let mut names: Vec<&str> = Vec::new();
        for part in parts() {
            match part {
                Component::ParentDir => {
                    if names.pop().is_none() {
                        folder.pop();
                    }
                }
                Component::Normal(name) => names.push(name.to_str()?),
                Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            }
        }
        let star = names.iter().position(|name| name.contains('*'));
        let starred = names.split_off(star.unwrap_or(names.len()));
        folder.extend(names);
        let starred: Vec<String> = starred.into_iter().map(str::to_owned).collect();
        if item.ends_with(std::path::is_separator) {
            Some(Permit::of(folder, Form::In(starred)))
        } else if item.ends_with('*') {
            Some(Permit::of(folder, Form::Below(starred)))
        } else if star.is_some() {
            Some(Permit::of(folder, Form::At(starred)))
        } else {
            Permit::one(folder)
        }
    }

    fn of(folder: PathBuf, form: Form) -> Permit {
        let real = crate::real_folder(&folder);
        Permit { folder, real, form }
    }

    fn one(mut path: PathBuf) -> Option<Permit> {
        let name = path.file_name()?.to_owned();
        path.pop();
        Some(Permit::of(path, Form::File(name)))
    }

    /// The file at the absolute `path`, wherever a link there leads. A star in `path` is a plain
    /// character.
    pub fn file(path: &Path) -> Permit {
        Permit::one(plain_path(path)).unwrap_or_else(|| Permit::of(path.into(), Form::At(vec![])))
    }

    /// The files directly in the folder at the absolute `path`, not those of its subfolders. A
    /// star in `path` is a plain character.
    pub fn folder(path: &Path) -> Permit {
        Permit::of(plain_path(path), Form::In(Vec::new()))
    }

    /// Every file below the folder at the absolute `path`, at any depth. A star in `path` is a
    /// plain character. A path that holds a `..` is taken by its real path, never by its text: the
    /// system goes through a link before the `..`.
    pub fn below(path: &Path) -> Permit {
        let folder = match path.components().any(|part| part == Component::ParentDir) {
            // An unknown real path keeps its `..`, and no plain path lies below it.
            true => crate::real_folder(path).unwrap_or_else(|| path.to_path_buf()),
            false => path.to_path_buf(),
        };
        Permit::of(folder, Form::Below(vec!["*".to_owned()]))
    }

    /// Whether the text of the absolute `path`, with no `.` and `..` ([`plain_path`]), lies at this
    /// permit.
    fn permits(&self, path: &Path) -> bool {
        self.rests(path).any(|rest| self.names(&rest))
    }

    /// Whether this permit takes the names `rest` after its folder.
    fn names(&self, rest: &[&OsStr]) -> bool {
        match &self.form {
            Form::Every => true,
            Form::File(name) => matches!(rest, [only] if same_name(only, name)),
            Form::At(names) => after(names, rest) == Some(0),
            Form::In(names) => after(names, rest) == Some(1),
            Form::Below(names) => after(names, rest).is_some(),
        }
    }

    /// Whether the file asked for at `path`, which this permit names, may have its real path at
    /// `real`: wherever a permit of one file or of every path leads; else at any depth below the
    /// folder of `path` itself. A star of the folder part stands there for the very name it matched
    /// in `path`, so a link does not lead into a neighbour's folder, and that name is not resolved:
    /// it may be a link too. A star as the last character covers its depths itself.
    fn reaches(&self, path: &Path, real: &Path) -> bool {
        let starred = match &self.form {
            Form::Every | Form::File(_) => return true,
            Form::Below(_) => return false,
            Form::At(names) => names.len().saturating_sub(1),
            Form::In(names) => names.len(),
        };
        let below = |asked: &[&OsStr], rest: &[&OsStr]| {
            rest.len() > starred
                && (asked.iter().zip(rest).take(starred)).all(|(a, b)| same_name(a, b))
        };
        self.rests(path)
            .filter(|asked| self.names(asked))
            .any(|asked| self.rests(real).any(|rest| below(&asked, &rest)))
    }

    /// The names of `path` after the folder, as given and by its real path; one empty list for a
    /// permit of every path.
    fn rests<'p>(&self, path: &'p Path) -> impl Iterator<Item = Vec<&'p OsStr>> {
        let every = matches!(self.form, Form::Every).then(Vec::new);
        let own = [Some(&self.folder), self.real.as_ref()]
            .into_iter()
            .flatten()
            .filter(move |_| !matches!(self.form, Form::Every))
            .filter_map(move |folder| rest(path, folder));
        every.into_iter().chain(own)
    }
}

/// The names of `path` after `folder`; none where it does not lie there or holds a `..` after it.
fn rest<'p>(path: &'p Path, folder: &Path) -> Option<Vec<&'p OsStr>> {
    let mut parts = path.components();
    for own in folder.components() {
        if !same(parts.next()?, own) {
            return None;
        }
    }
    parts
        .map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// How many names of `rest` are left after the patterns `names`; none where they do not match.
fn after(names: &[String], rest: &[&OsStr]) -> Option<usize> {
    let left = rest.len().checked_sub(names.len())?;
    names
        .iter()
        .zip(rest)
        .all(|(pattern, name)| fits(pattern, name))
        .then_some(left)
}

fn same(a: Component<'_>, b: Component<'_>) -> bool {
    match (a, b) {
        (Component::Prefix(a), Component::Prefix(b)) => match (a.kind(), b.kind()) {
            (
                Prefix::Disk(a) | Prefix::VerbatimDisk(a),
                Prefix::Disk(b) | Prefix::VerbatimDisk(b),
            ) => a.eq_ignore_ascii_case(&b),
            (
                Prefix::UNC(a, c) | Prefix::VerbatimUNC(a, c),
                Prefix::UNC(b, d) | Prefix::VerbatimUNC(b, d),
            ) => same_name(a, b) && same_name(c, d),
            _ => same_name(a.as_os_str(), b.as_os_str()),
        },
        (Component::Normal(a), Component::Normal(b)) => same_name(a, b),
        (a, b) => a == b,
    }
}

/// Two names: the letter case counts, as in gs (measured on macOS), but on Windows, where names
/// that differ in it only are to be taken as the same
/// (https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file); gs there: `TO MEASURE`.
fn same_name(a: &OsStr, b: &OsStr) -> bool {
    match cfg!(windows) {
        true => a.eq_ignore_ascii_case(b),
        false => a == b,
    }
}

/// Whether `name` is `pattern`, each star of it a run of characters.
fn fits(pattern: &str, name: &OsStr) -> bool {
    let fold = |text: &[u8]| match cfg!(windows) {
        true => text.to_ascii_lowercase(),
        false => text.to_vec(),
    };
    let (pattern, name) = (fold(pattern.as_bytes()), fold(name.as_encoded_bytes()));
    let mut runs = pattern.split(|&byte| byte == b'*');
    let Some(mut left) = runs.next().and_then(|head| name.strip_prefix(head)) else {
        return false;
    };
    // The last run stands at the end, the ones between at their first place.
    let Some(tail) = runs.next_back() else {
        return left.is_empty();
    };
    for run in runs.filter(|run| !run.is_empty()) {
        let Some(at) = left.windows(run.len()).position(|part| part == run) else {
            return false;
        };
        left = left.get(at + run.len()..).unwrap_or_default();
    }
    left.ends_with(tail)
}

/// `path` without its `.` and `..`, taken out as text: a `..` cancels the name before it and never
/// goes above the root.
pub fn plain_path(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            other => plain.push(other),
        }
    }
    plain
}

/// Open the regular file at `path`, with no check where it lies. What is not a regular file (a
/// FIFO, a device, a folder) is refused unopened, since an open may block or have side effects;
/// the open does not block ([`crate::open_read`]), and the handle is checked again against a swap.
/// On Windows a path with a device name in it is refused before the look (D6).
pub fn open_regular(path: &Path) -> Result<File, AccessError> {
    if cfg!(windows) && path.components().any(is_device) {
        return Err(AccessError::NotFile);
    }
    if !std::fs::metadata(path)?.is_file() {
        return Err(AccessError::NotFile);
    }
    let file = crate::open_read(path)?;
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(AccessError::NotFile),
    }
}

fn is_device(part: Component<'_>) -> bool {
    let name = match part {
        Component::Normal(name) => name,
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::DeviceNS(name) | Prefix::Verbatim(name) => name,
            _ => return false,
        },
        _ => return false,
    };
    is_device_name(&name.to_string_lossy())
}

/// Open the regular file at the absolute `path`, with no `.` and `..` in it ([`plain_path`]), under
/// `permits`. A path that no permit names is refused by its text, before any look at the file
/// system: the answer does not tell whether it exists, and no network share is asked. Then the
/// opened handle is checked by its real path: it lies at a permit itself or below the folder of the
/// permit that names the path, each star of that folder as in the path, so a link does not lead out
/// of a permitted folder. The caller reads from the handle returned, so nothing is swapped between
/// the check and the read.
pub fn open_permitted(path: &Path, permits: &[Permit]) -> Result<File, AccessError> {
    let naming: Vec<&Permit> = permits.iter().filter(|p| p.permits(path)).collect();
    if naming.is_empty() {
        return Err(AccessError::NotPermitted);
    }
    let file = open_regular(path)?;
    let real = crate::real_path(&file).ok_or(AccessError::RealPathUnknown)?;
    match naming.iter().any(|p| p.reaches(path, &real)) || permits.iter().any(|p| p.permits(&real))
    {
        true => Ok(file),
        false => Err(AccessError::NotPermitted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of the gs tables `s1369_reach`, `s1369_star` and `s1369_rel` that differ, by the
    /// text alone; then the gate over a small folder with links.
    #[test]
    fn permits_by_the_measured_table() {
        #[cfg(unix)]
        let (list, cwd) = (":", Path::new("/w/c.d"));
        #[cfg(windows)]
        let (list, cwd) = (";", Path::new(r"C:\w\c.d"));
        let two = format!("/w/z/{list}{list}/w/c.d/{list}");
        // The files: `direct`, `deep`, `other` of the measurement, and one far below.
        let targets = [
            "/w/c.d/f.dat",
            "/w/c.d/sub/f.dat",
            "/w/c.e/f.dat",
            "/w/c.d/sub/x/f.dat",
        ];
        for (item, permitted) in [
            ("/w/c.d", [false, false, false, false]),
            ("/w/c.d/", [true, false, false, false]),
            (two.as_str(), [true, false, false, false]),
            ("/w/c.d/../c.e/f.dat", [false, false, true, false]),
            ("/w/c.d/*", [true, true, false, true]),
            ("/w/c.d/*.dat", [true, false, false, false]),
            ("/w/c.d/f*.dat", [true, false, false, false]),
            ("/w/c.d/s*", [false, true, false, true]),
            ("/w/c.d*", [true, true, false, true]),
            ("/w/c.*/", [true, false, true, false]),
            ("/w/c.*/f.dat", [true, false, true, false]),
            ("/w/c.d/*/f.dat", [false, true, false, false]),
            ("/w/c.*/*", [true, true, true, true]),
            ("/w/c.d/?.dat", [false, false, false, false]),
            ("*", [true, true, true, true]),
            ("sub/", [false, true, false, false]),
        ] {
            let permits = Permit::list(item, cwd);
            for (target, permitted) in targets.iter().zip(permitted) {
                // On Windows the drive of `cwd`.
                let path = cwd.join(target);
                assert_eq!(
                    permits.iter().any(|p| p.permits(&path)),
                    permitted,
                    "{item} {target}"
                );
            }
        }
        // A share is refused by its text: the comparison takes no file system.
        #[cfg(windows)]
        assert_eq!(
            open_permitted(
                Path::new(r"\\server\share\x"),
                &Permit::list(r"C:\w\*", cwd)
            )
            .err(),
            Some(AccessError::NotPermitted)
        );
        #[cfg(unix)]
        gate();
    }

    /// `u1/icc/in` leads to `u1/icc/sub/f`, `u1/icc/out` and `u1/key` to `u2/private/f`,
    /// `u1/icc/up` to the neighbour's `u2/icc/f`, `u1/icc/far` to `u2/icc/sub/f`, the folder
    /// `u3/icc` to `u2/private`, `cwd` to the folder itself.
    #[cfg(unix)]
    fn gate() {
        use std::os::unix::fs::symlink;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!("ifpdf-s1369-gate-{}", std::process::id()));
        let _cleanup = Cleanup(root.clone());
        for folder in ["u1/icc/sub", "u2/icc/sub", "u2/private", "u3"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let root = crate::real_folder(&root).unwrap();
        for file in [
            "u1/icc/f",
            "u1/icc/sub/f",
            "u2/icc/f",
            "u2/icc/sub/f",
            "u2/private/f",
        ] {
            std::fs::write(root.join(file), b"data").unwrap();
        }
        symlink("sub/f", root.join("u1/icc/in")).unwrap();
        symlink("../../u2/private/f", root.join("u1/icc/out")).unwrap();
        symlink("../../u2/icc/f", root.join("u1/icc/up")).unwrap();
        symlink("../../u2/icc/sub/f", root.join("u1/icc/far")).unwrap();
        symlink("../u2/private/f", root.join("u1/key")).unwrap();
        symlink("../u2/private", root.join("u3/icc")).unwrap();
        symlink(".", root.join("cwd")).unwrap();
        let no = Some(AccessError::NotPermitted);
        for (item, file, error) in [
            ("u1/icc/", "u1/icc/f", None),
            ("u1/icc/", "u1/icc/in", None),
            ("u1/icc/", "u1/icc/out", no),
            ("u1/icc/", "u1/icc/none", Some(AccessError::Missing)),
            ("u1/icc/", "u2/none", no),
            ("u1/icc/out", "u1/icc/out", None),
            ("*", "u1/icc/out", None),
            ("u1/icc/*", "u1/icc/out", no),
            ("u1/icc/o*t", "u1/icc/out", no),
            ("u1/icc/*n", "u1/icc/in", None),
            ("*/icc/", "u1/icc/in", None),
            ("*/icc/", "u1/icc/up", None),
            ("*/icc/", "u1/icc/out", no),
            ("*/icc/", "u1/icc/far", no),
            ("*/key", "u1/key", no),
            ("*/icc/", "u3/icc/f", no),
            ("u1/icc/", "cwd/u1/icc/f", no),
            ("cwd/u1/icc/", "cwd/u1/icc/f", None),
            ("u1/*", "u1/icc", Some(AccessError::NotFile)),
        ] {
            let opened = open_permitted(&root.join(file), &Permit::list(item, &root));
            assert_eq!(opened.err(), error, "{item} {file}");
        }
    }

    /// The text rule, on every platform; the gate asks it on Windows only.
    #[test]
    fn device_names() {
        for name in ["COM1", "com1.txt", "NUL:", "COM1 .x", "COM¹", "CONIN$"] {
            assert!(is_device_name(name), "{name}");
        }
        for name in ["COM10", "COM", "xCOM1"] {
            assert!(!is_device_name(name), "{name}");
        }
    }
}
