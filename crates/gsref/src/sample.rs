//! Sampled runs of row-driven test suites: with `PDFE_SUITE_SAMPLE=<n>` a suite renders and
//! compares only every n-th row — the rows whose index in the suite's stable order (the
//! order of its file of rows) is a multiple of n; without the variable — every row, as
//! before. The quick checks of executors set it; the full run and CI never do. One rule for
//! every suite: [`Sample::keeps`].

/// The environment variable of the sample.
pub const VAR: &str = "PDFE_SUITE_SAMPLE";

/// Which rows of a suite run: all, or every n-th (n ≥ 2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample(Option<usize>);

impl Sample {
    /// Every row.
    pub const ALL: Sample = Sample(None);

    /// The sample of the environment ([`VAR`]); a value that is not a positive integer is an
    /// error (the suite stops: a wrong value must not quietly run a different set of rows).
    pub fn from_env() -> Result<Sample, String> {
        let value = std::env::var(VAR).ok();
        Sample::parse(value.as_deref())
    }

    /// The sample of a value of [`VAR`]: none or `1` — every row; `n` ≥ 2 — every n-th row.
    pub fn parse(value: Option<&str>) -> Result<Sample, String> {
        let Some(value) = value else {
            return Ok(Sample::ALL);
        };
        match value.trim().parse::<usize>() {
            Ok(0) | Err(_) => Err(format!("{VAR}={value:?}: expected a positive integer")),
            Ok(1) => Ok(Sample::ALL),
            Ok(n) => Ok(Sample(Some(n))),
        }
    }

    /// `n` of «every n-th row»; `None` — every row.
    pub fn every(self) -> Option<usize> {
        self.0
    }

    /// Whether the row with index `index` in the suite's stable order runs.
    pub fn keeps(self, index: usize) -> bool {
        self.0.is_none_or(|n| index.is_multiple_of(n))
    }

    /// The rows that run, in their order: [`Sample::keeps`] by the index in `rows`.
    pub fn pick<T>(self, rows: Vec<T>) -> Vec<T> {
        if self.0.is_none() {
            return rows;
        }
        rows.into_iter()
            .enumerate()
            .filter(|(k, _)| self.keeps(*k))
            .map(|(_, row)| row)
            .collect()
    }

    /// Line of the test output with the count of rows run (only for a sample: the full run
    /// prints its own count).
    pub fn note(self, suite: &str, run: usize, total: usize) {
        if let Some(n) = self.0 {
            eprintln!("{suite}: {VAR}={n}: {run} of {total} rows run");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        assert_eq!(Sample::parse(None), Ok(Sample::ALL));
        assert_eq!(Sample::parse(Some("1")), Ok(Sample::ALL));
        assert_eq!(Sample::parse(Some("20")), Ok(Sample(Some(20))));
        for bad in ["0", "", "x", "-3", "2.5"] {
            assert!(Sample::parse(Some(bad)).is_err(), "{bad:?}");
        }
    }

    /// Every n-th row by index, starting with the first; all rows without a sample.
    #[test]
    fn rows() {
        let rows: Vec<usize> = (0..45).collect();
        assert_eq!(Sample::ALL.pick(rows.clone()), rows);
        assert_eq!(Sample(Some(20)).pick(rows.clone()), vec![0, 20, 40]);
        let picked = Sample(Some(7)).pick(rows.clone());
        assert_eq!(picked.len(), rows.len().div_ceil(7));
        assert!(picked.iter().all(|k| k % 7 == 0));
    }
}
