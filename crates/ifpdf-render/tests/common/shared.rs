//! Work shared by the jobs of one test process: the gs reference read from the cache without
//! the one-gs lock, and the sample of rows ([`gsref::sample`]); the own render reduced to
//! [`Seen`], once per input and options ([`seen`]).

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use ifpdf_render::{Error, Options, Rendered, Spent};

/// The gs reference of `input` (page 1) by `recipe`. gs runs one process at a time: `lock`
/// is taken only when the cache has no entry for the job, i.e. when gs may run; a cache
/// hit reads the entry without it, so the jobs of a suite read their references in
/// parallel. An entry that the cache itself rejects on a hit (a «gs.memory» refusal
/// recorded under a smaller memory budget than the cache now has) is rebuilt without the
/// lock — the test caches use one budget, so it does not happen in a suite run.
///
pub fn reference(
    cache: &gsref::Cache,
    input: &gsref::Input,
    recipe: &gsref::Recipe,
    lock: &Mutex<()>,
) -> Result<(gsref::Rendered, bool), gsref::RefError> {
    let _gs = (!cache.entry_dir(input, 1, recipe).is_dir())
        .then(|| lock.lock().unwrap_or_else(|e| e.into_inner()));
    gsref::reference(cache, input, 1, recipe)
}

/// [`reference`] with the `tiffsep` composite (`gsref::reference_full`); the lock the same way.
pub fn reference_full(
    cache: &gsref::Cache,
    input: &gsref::Input,
    recipe: &gsref::Recipe,
    lock: &Mutex<()>,
) -> Result<(gsref::Rendered, bool), gsref::RefError> {
    let _gs = (!cache.entry_dir(input, 1, recipe).is_dir())
        .then(|| lock.lock().unwrap_or_else(|e| e.into_inner()));
    gsref::reference_full(cache, input, 1, recipe)
}

/// The rows of a suite that run: all, or the sample of `PDFE_SUITE_SAMPLE`
/// ([`gsref::sample::Sample`]) by the row's index in `rows` — the suite's stable order, the
/// order of its file of rows. `filtered` — the suite's own filter by name (`PDFE_SHADE_ONLY`
/// and the like) is set: it decides alone, every row it names runs. Under a sample the count
/// of rows run is printed. Returns the rows and whether the sample left some out (then
/// checks of the whole file, such as «a row of the file without a job», do not apply). A
/// rewrite of the file of rows (`PDFE_RENDER_REGEN=1`) needs every row: under a sample it
/// stops.
pub fn sample<T>(suite: &str, rows: Vec<T>, filtered: bool) -> (Vec<T>, bool) {
    let sample = if filtered {
        gsref::sample::Sample::ALL
    } else {
        gsref::sample::Sample::from_env().unwrap_or_else(|e| panic!("{suite}: {e}"))
    };
    let cut = sample != gsref::sample::Sample::ALL;
    assert!(
        !(cut && std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1")),
        "{suite}: PDFE_RENDER_REGEN=1 rewrites the whole file — unset {}",
        gsref::sample::VAR
    );
    let total = rows.len();
    let rows = sample.pick(rows);
    sample.note(suite, rows.len(), total);
    (rows, cut)
}

/// What the checks of a suite take from its own render: the plate hash ([`super::plates_hash`]
/// of [`super::to_gsref`]), the size, the warning and repair codes, the texts of the
/// `pdf.by_standard` warnings and the counts.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub hash: String,
    pub width: u32,
    pub height: u32,
    pub codes: Vec<&'static str>,
    pub noted: Vec<String>,
    pub spent: Spent,
}

impl Seen {
    pub fn of(r: &Rendered) -> Seen {
        let g = super::to_gsref(&r.plates);
        Seen {
            hash: super::plates_hash(&g),
            width: g.width,
            height: g.height,
            codes: r
                .warnings
                .iter()
                .chain(&r.repairs)
                .map(|w| w.code)
                .collect(),
            noted: r
                .warnings
                .iter()
                .filter(|w| w.code == "pdf.by_standard")
                .map(|w| w.text.clone())
                .collect(),
            spent: r.spent,
        }
    }

    /// `<width>x<height>`, as the files of rows write it.
    pub fn size(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }
}

/// A render path of a suite: input bytes and options to a render.
pub type RenderFn = fn(&[u8], &Options) -> Result<Rendered, Error>;

/// `render(pdf, options)` reduced to [`Seen`], once per process ([`memo`]).
pub fn seen(pdf: &[u8], options: &Options, render: RenderFn) -> Result<Seen, Error> {
    memo_at(render as usize, pdf, options, || {
        render(pdf, options).map(|r| Seen::of(&r))
    })
}

/// `own(pdf, options)` — a suite's own render reduced to what its checks take — once per
/// process for one path, input and options: `hashes` and `with_gs` of a suite render the same
/// jobs; the same input with the same options gives the same render (principle 5), so the
/// second caller takes the first one's result. The key is the path (`own` as a function
/// pointer, which gets the same bytes and options the key holds), the input bytes and the
/// whole `Options`. A caller that needs the raster itself (a difference dump) renders again.
/// `seen_cache_equals_render` (`synthetic.rs`) compares the cache with renders without it.
///
pub fn memo<T: Clone + Send + Sync + 'static>(
    pdf: &[u8],
    options: &Options,
    own: fn(&[u8], &Options) -> Result<T, Error>,
) -> Result<T, Error> {
    memo_at(own as usize, pdf, options, || own(pdf, options))
}

/// Cell of [`memo_at`]: filled once, the other callers wait for it.
type Cell = Arc<OnceLock<Box<dyn Any + Send + Sync>>>;

fn memo_at<T: Clone + Send + Sync + 'static>(
    path: usize,
    pdf: &[u8],
    options: &Options,
    make: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    type Memo = BTreeMap<Vec<u8>, Vec<(usize, Options, Cell)>>;
    static MEMO: Mutex<Memo> = Mutex::new(BTreeMap::new());
    let cell = {
        let mut memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        let list = memo.entry(pdf.to_vec()).or_default();
        match list.iter().find(|(p, o, _)| *p == path && o == options) {
            Some((_, _, cell)) => cell.clone(),
            None => {
                let cell = Cell::default();
                list.push((path, options.clone(), cell.clone()));
                cell
            }
        }
    };
    cell.get_or_init(|| Box::new(make()))
        .downcast_ref::<Result<T, Error>>()
        .expect("one value type per render path")
        .clone()
}
