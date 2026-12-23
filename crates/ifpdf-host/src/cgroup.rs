//! The cgroup memory limit of the process on Linux, as functions over the contents of
//! `/proc/self/cgroup` and `/proc/self/mountinfo` and a reader of the limit files: the reads
//! themselves are in [`crate::physical_memory`] (Linux only), the tests feed fake contents.
//!
//! Sources: the line formats of `/proc/self/cgroup` — cgroups(7),
//! https://man7.org/linux/man-pages/man7/cgroups.7.html; of `/proc/self/mountinfo` —
//! proc_pid_mountinfo(5), https://man7.org/linux/man-pages/man5/proc_pid_mountinfo.5.html; the
//! limit files — `memory.max` of cgroup v2 (https://docs.kernel.org/admin-guide/cgroup-v2.html,
//! "memory.max") and `memory.limit_in_bytes` of cgroup v1
//! (https://docs.kernel.org/admin-guide/cgroup-v1/memory.html).

use std::path::{Component, Path, PathBuf};

/// The cgroup version whose memory controller holds the process.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Version {
    V1,
    V2,
}

impl Version {
    /// The limit file of a cgroup directory.
    fn file(self) -> &'static str {
        match self {
            Version::V1 => "memory.limit_in_bytes",
            Version::V2 => "memory.max",
        }
    }
}

/// The cgroup path of the process from `/proc/self/cgroup` (lines
/// `hierarchy-ID:controller-list:cgroup-path`): the v1 line whose controller list holds `memory`,
/// else the v2 line `0::path`.
fn cgroup_path(cgroup: &str) -> Option<(Version, &str)> {
    let mut v2 = None;
    for line in cgroup.lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(id), Some(controllers), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if controllers.split(',').any(|name| name == "memory") {
            return Some((Version::V1, path));
        }
        if id == "0" && controllers.is_empty() && v2.is_none() {
            v2 = Some(path);
        }
    }
    v2.map(|path| (Version::V2, path))
}

/// The cgroup directory of the path `path` from `/proc/self/mountinfo` (fields: mount ID, parent
/// ID, `major:minor`, root, mount point, mount options, optional fields, `-`, filesystem type,
/// source, super options): the first mount of the version (`cgroup2`, or `cgroup` with `memory`
/// among its super options) whose root holds `path`; the directory is the mount point plus `path`
/// relative to that root. Returns the mount point and the directory.
fn directory(mountinfo: &str, version: Version, path: &str) -> Option<(PathBuf, PathBuf)> {
    mountinfo.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let root = fields.nth(3)?;
        let point = fields.next()?;
        let mut tail = fields.skip_while(|&field| field != "-").skip(1);
        let kind = tail.next()?;
        let options = tail.nth(1).unwrap_or("");
        let matches = match version {
            Version::V2 => kind == "cgroup2",
            Version::V1 => kind == "cgroup" && options.split(',').any(|name| name == "memory"),
        };
        if !matches {
            return None;
        }
        let relative = Path::new(path).strip_prefix(root).ok()?;
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        let point = PathBuf::from(point);
        let mut dir = point.clone();
        if !relative.as_os_str().is_empty() {
            dir.push(relative);
        }
        Some((point, dir))
    })
}

/// The memory limit of the process's cgroup, bytes: the least over its directory and the
/// ancestors up to the mount point of the limit files that `read` returns (v2 `max` and a missing
/// or unreadable file: no limit at that level). `None` — no limit: no matching line or mount, no
/// limit at any level, or a limit file whose value does not parse.
pub(crate) fn memory_limit(
    cgroup: &str,
    mountinfo: &str,
    read: impl Fn(&Path) -> Option<String>,
) -> Option<u64> {
    let (version, path) = cgroup_path(cgroup)?;
    let (point, dir) = directory(mountinfo, version, path)?;
    let mut least: Option<u64> = None;
    for level in dir
        .ancestors()
        .take_while(|level| level.starts_with(&point))
    {
        let Some(text) = read(&level.join(version.file())) else {
            continue;
        };
        let text = text.trim();
        if version == Version::V2 && text == "max" {
            continue;
        }
        let value: u64 = text.parse().ok()?;
        least = Some(least.map_or(value, |least| least.min(value)));
    }
    least
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A reader of fake limit files.
    fn files(list: &[(&str, &str)]) -> impl Fn(&Path) -> Option<String> {
        let map: HashMap<PathBuf, String> = list
            .iter()
            .map(|&(path, text)| (PathBuf::from(path), text.to_owned()))
            .collect();
        move |path| map.get(path).cloned()
    }

    const GIB: u64 = 1 << 30;

    /// v2: the limit of an ancestor below the leaf's `max`, the mount point without a limit file
    /// (the root cgroup). Catches reading only the leaf, `max` taken as an error, and the
    /// missing file of the root dropping the limit.
    #[test]
    fn v2_least_over_ancestors() {
        let mountinfo = "30 23 0:26 / /sys/fs/cgroup rw,nosuid shared:4 - cgroup2 cgroup2 rw\n";
        let read = files(&[
            ("/sys/fs/cgroup/a/b/memory.max", "max\n"),
            ("/sys/fs/cgroup/a/memory.max", "2147483648\n"),
        ]);
        assert_eq!(memory_limit("0::/a/b\n", mountinfo, read), Some(2 * GIB));
    }

    /// v1 in a hybrid layout: memory on the v1 hierarchy `cpuacct,memory`, a lower v2 limit
    /// beside it. Catches a controller list read as one name and v2 chosen where memory is on v1.
    #[test]
    fn v1_memory_in_hybrid_layout() {
        let cgroup = "0::/x\n4:cpuacct,memory:/y\n1:name=systemd:/y\n";
        let mountinfo = "\
25 23 0:22 / /sys/fs/cgroup/unified rw shared:5 - cgroup2 cgroup2 rw
26 23 0:23 / /sys/fs/cgroup/cpu,cpuacct,memory rw shared:6 - cgroup cgroup rw,cpuacct,memory
";
        let read = files(&[
            ("/sys/fs/cgroup/unified/x/memory.max", "1073741824\n"),
            (
                "/sys/fs/cgroup/cpu,cpuacct,memory/y/memory.limit_in_bytes",
                "3221225472\n",
            ),
        ]);
        assert_eq!(memory_limit(cgroup, mountinfo, read), Some(3 * GIB));
    }

    /// A mount whose root is not `/` (the container case): the directory is the mount point plus
    /// the path relative to the root. Catches joining the full cgroup path onto the mount point.
    #[test]
    fn mount_root_is_stripped() {
        let mountinfo = "40 35 0:26 /y /sys/fs/cgroup ro,nosuid - cgroup2 cgroup2 rw\n";
        let read = files(&[
            ("/sys/fs/cgroup/z/memory.max", "1073741824\n"),
            ("/sys/fs/cgroup/y/z/memory.max", "4294967296\n"),
        ]);
        assert_eq!(memory_limit("0::/y/z\n", mountinfo, read), Some(GIB));
    }
}
