//! The run resources: the threads and the page render memory limit, the machine default and the
//! parse of a memory size. They are not in the engine options: the output does not depend on them,
//! only the speed and the 'not enough memory' refusal. Beside them, the cancel flag of the run.
//!

use crate::Cancel;

/// The default library render memory limit: 4 GiB (`ifpdf_render::Limits`).
pub const LIBRARY_MEMORY: u64 = 4 << 30;

/// The share of the machine's physical memory in the operations default: ¾ (¼ for the system, cache
/// and neighbours; 128 GiB → 96 GiB).
pub const MACHINE_SHARE: (u64, u64) = (3, 4);

/// The upper bound of `threads` on CLI and MCP input: more — `resources.invalid` /
/// `arguments.invalid` before the run. The library does not bound from above: writers compute the
/// window with saturation.
pub const MAX_THREADS: usize = 1024;

/// Run resources: threads, the page render memory limit and the cancel flag.
///
/// Equality compares the settings only: any two [`Cancel`] flags are equal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resources {
    /// Threads of compression and painting; at least 1.
    pub threads: usize,
    /// The limit of the page render memory estimate, in bytes.
    pub memory: u64,
    /// The cancel flag of the run: a clone kept by the caller and set from any thread stops the
    /// run with `render.cancelled`. A new unset flag by default.
    pub cancel: Cancel,
}

/// The library default: one thread, 4 GiB — `Registry::run` without a host.
impl Default for Resources {
    fn default() -> Self {
        Resources {
            threads: 1,
            memory: LIBRARY_MEMORY,
            cancel: Cancel::new(),
        }
    }
}

impl Resources {
    /// The operations default (CLI, MCP): all cores `cores`, ¾ of physical memory `physical`. If
    /// the memory cannot be found out — 4 GiB and a warning text. The cancel flag is a new unset one.
    pub fn for_machine(cores: usize, physical: Option<u64>) -> (Resources, Option<String>) {
        let threads = cores.max(1);
        match physical {
            Some(bytes) if bytes > 0 => {
                let (num, den) = MACHINE_SHARE;
                let memory = u64::try_from(u128::from(bytes) * u128::from(num) / u128::from(den))
                    .unwrap_or(u64::MAX);
                (
                    Resources {
                        threads,
                        memory,
                        cancel: Cancel::new(),
                    },
                    None,
                )
            }
            _ => (
                Resources {
                    threads,
                    memory: LIBRARY_MEMORY,
                    cancel: Cancel::new(),
                },
                Some(format!(
                    "physical memory of the machine is not determined; memory limit is {LIBRARY_MEMORY} bytes"
                )),
            ),
        }
    }

    /// A memory size: an integer number of bytes or with a unit `KiB`, `MiB`, `GiB`, `TiB` (by
    /// 1024) or `KB`, `MB`, `GB`, `TB` (by 1000), `B`; no fractions.
    pub fn parse_memory(text: &str) -> Result<u64, String> {
        let text = text.trim();
        let split = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        let (digits, unit) = text.split_at(split);
        let value: u64 = digits
            .parse()
            .map_err(|_| format!("memory size {text:?}: an integer and a unit are required"))?;
        let scale: u64 = match unit.trim() {
            "" | "B" => 1,
            "KiB" => 1 << 10,
            "MiB" => 1 << 20,
            "GiB" => 1 << 30,
            "TiB" => 1 << 40,
            "KB" => 1_000,
            "MB" => 1_000_000,
            "GB" => 1_000_000_000,
            "TB" => 1_000_000_000_000,
            other => {
                return Err(format!("memory size {text:?}: unknown unit {other:?}"));
            }
        };
        let bytes = value
            .checked_mul(scale)
            .ok_or_else(|| format!("memory size {text:?} exceeds 2⁶⁴"))?;
        if bytes == 0 {
            return Err(format!("memory size {text:?}: zero"));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_share_and_fallback() {
        let (r, warning) = Resources::for_machine(18, Some(128 << 30));
        assert_eq!(
            r,
            Resources {
                threads: 18,
                memory: 96 << 30,
                ..Resources::default()
            }
        );
        assert!(warning.is_none());
        let (r, warning) = Resources::for_machine(0, None);
        assert_eq!(
            r,
            Resources {
                threads: 1,
                memory: LIBRARY_MEMORY,
                ..Resources::default()
            }
        );
        assert!(warning.is_some());
    }

    #[test]
    fn memory_sizes() {
        assert_eq!(Resources::parse_memory("8GiB"), Ok(8 << 30));
        assert_eq!(Resources::parse_memory("512MiB"), Ok(512 << 20));
        assert_eq!(Resources::parse_memory("2TB"), Ok(2_000_000_000_000));
        assert_eq!(Resources::parse_memory("4096"), Ok(4096));
        assert_eq!(Resources::parse_memory("1 GiB"), Ok(1 << 30));
        for bad in ["", "GiB", "1.5GiB", "8gb", "0", "99999999999TiB", "-1"] {
            assert!(Resources::parse_memory(bad).is_err(), "{bad}");
        }
    }
}
