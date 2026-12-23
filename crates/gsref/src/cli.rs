//! Command line of the stand: argument parsing and the run. The binary `gsref` calls [`main`]
//! without sides of its own; the example `render_stand` of the crate `ifpdf-render` — with the
//! side `pdfe`.
//!
//! Exit codes of `run` — by the worst result, checked in order: 1 — there is a 'divergence' or
//! 'side refusal'; otherwise 7 — 'review'; 3 — 'no reference'; 4 — 'not ready'; 5 — 'gs bands'; 9 —
//! 'by decision'; 6 — 'by the standard'; 8 — 'checked against gs bands'; otherwise 0; 2 — the run
//! is impossible. `ref`: 0, 3, 2.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::inputs::{self, Store};
use crate::progress::Progress;
use crate::report::{self, Meta, Timing};
use crate::run::{self, Plan};
use crate::side::{DirSide, Preview, Side, SideConfig};
use crate::{
    Annots, Cache, Device, Error, Options, PageBox, Profiles, Recipe, Thresholds, Verdict, manifest,
};

const USAGE: &str = "\
gsref manifest [--gs P] [--write] [--cellar C]
    без --write: разница с manifest.txt; код 0 — совпал, 2 — нет;
    --cellar C — манифест по кегам, распакованным в C (<C>/<формула>/<версия>)
gsref ref  --list L [--device D] [--dpi 72,300] [--box B] [--annots A] [--aa N] [--simulate]
           [--profiles F]
           [--cache C] [--inputs I] [--jobs N] [--gs P] [--gs-timeout S] [--rebuild] [--max-mpx N]
           [--out O]
gsref run  то же + --side preview|dir:R [--engine P] [--out O]

  --list L       TSV: путь[\\tметка[\\tстраницы[\\tтеги[\\tsha256]]]]; строки с # пропускаются;
                 относительный путь — от папки списка
  --device D     tiffsep (по умолчанию), psdcmyk16, png16m
  --dpi          разрешения через запятую, по умолчанию 72,300
  --box B        media (по умолчанию), crop, trim, bleed, art
  --annots A     print (по умолчанию) или none
  --aa N         1 или 4 (png16m и tiffsep)
  --simulate     -dOverprint=/simulate (только png16m)
  --profiles F   файл из четырёх строк «вид путь»: gray, rgb, cmyk, output; профиль
                 устройства — output, у png16m — rgb
  --cache C      корень кеша; иначе PDFE_GSREF_CACHE, иначе corpus-private/gsref основной копии
  --inputs I     хранилище входов; иначе corpus-private/gsref-inputs основной копии
  --jobs N       параллельных задач, по умолчанию 4
  --gs P         gs, по умолчанию /opt/homebrew/bin/gs
  --gs-timeout S таймаут gs, секунд, по умолчанию 300
  --rebuild      строить эталоны заново, не читая кеш
  --max-mpx N    предел суммы пикселей плоскостей страницы, млн, по умолчанию 8000 (страница
                 пачки при 600 dpi сверяется целиком)
  --cache-hi H   корень эталонов высокого разрешения (кадр single/bands); иначе
                 PDFE_GSREF_HI_CACHE, иначе <C>/hi при --cache, иначе corpus-private/gsref-hi
  --cache-max G  предел корня высокого разрешения, ГБ, по умолчанию 200 (вытеснение по
                 своей отметке доступа)
  --no-cache     эталоны — во временной папке, без чтения и записи кеша
  --gs-memory G  бюджет RSS gs, ГБ (10⁹), по умолчанию 32: оценка пика однопроходного gs выше
                 — эталон полосами gs; сторож снимает gs выше бюджета (итог gs.memory)
  --side-memory G предел памяти рендера своей стороны, ГиБ, по умолчанию 16
  --stand-memory G бюджет памяти процесса стенда на страницу кадра single, ГБ (10⁹), по
                 умолчанию 28: оценка «сторона (не меньше RSS процесса) + эталон + полосы
                 арбитра + запас сравнения» после рендера стороны больше — нет эталона
                 stand.limit, gs не запускается; на macOS большие страницы — с
                 MallocLargeCache=0 (иначе освобождённые большие блоки остаются в RSS)
  --whole        compare whole pages as before the stand by bands: the
                 side renders the page first, the reference is read whole
  --spool-max G  spool limit of the stand by bands per process, GB (10⁹), by default 32:
                 over it the outcome is stand.spool
  --resume       продолжить прогон в каталоге --out по его progress.jsonl
  --side         preview — цветопроба движка ifpdf -difPDFProof (рецепт png16m с
                 профилями; ключи — dpi, бокс, аннотации, сглаживание --aa; эталон — с картой
                 невстроенных шрифтов движка, его ключ png16m иной, чем у ref, и эталоны
                 строит сам run; при --aa 4 — класс «край сглаживания»);
                 dir:R — файлы R/<sha256 входа>/p<N>-<ключ рецепта>/
  --engine P     бинарник ifpdf, по умолчанию target/release/ifpdf корня
                 workspace
  --out O        каталог отчёта; иначе <кеш>/reports/<side>-<device>-<время>

коды run: 1 — расхождение или отказ стороны; 7 — разбор (однопроходный эталон gs отличается
от полос gs вне сдвига без признака потери); 3 — нет эталона; 4 — не умеем; 5 — gs полосами
(эталон не однопроходный, страница не сверялась); 9 — по решению (сторона подставила
невстроенный CID-шрифт своим TTF, рендер равен эталону gs с тем же TTF); 6 — по стандарту
(сторона нарисовала по стандарту там, где gs иначе; разница объяснена); 8 — сверено с полосами gs (эталон — полосы
gs: однопроходный за бюджетом или неполон); 0 — иначе;
2 — прогон невозможен (аргументы, манифест, кеш, не macOS). ref: 0, 3 или 2";

/// Default memory limit for rendering the own side: 16 GiB — not the 4 GiB of the library (`b3-11`
/// at 600 dpi — 4.09 GB) and below the 32 GB watchdog.
pub const SIDE_MEMORY: u64 = 16 << 30;

/// Default limit of the sum of pixels of the page planes, millions: for the budget of the own side
/// and gs — `b3-11` at 600 dpi (4.07·10⁹ plate samples) is compared whole; it was 1000.
///
pub const MAX_MPX: u64 = 8000;

#[derive(Debug)]
struct Config {
    command: String,
    list: Option<PathBuf>,
    device: Device,
    dpis: Vec<u32>,
    page_box: PageBox,
    annots: Annots,
    aa: u8,
    simulate: bool,
    profiles: Option<PathBuf>,
    cache: Option<PathBuf>,
    inputs: Option<PathBuf>,
    jobs: usize,
    gs: PathBuf,
    timeout: u64,
    rebuild: bool,
    max_mpx: u64,
    gs_memory: u64,
    side_memory: u64,
    stand_memory: u64,
    whole: bool,
    spool_max: u64,
    resume: bool,
    cache_hi: Option<PathBuf>,
    cache_max: u64,
    no_cache: bool,
    side: Option<String>,
    engine: Option<PathBuf>,
    out: Option<PathBuf>,
    write: bool,
    cellar: Option<PathBuf>,
}

fn args_error(message: impl Into<String>) -> Error {
    Error::new("args", message)
}

fn parse(args: &[String]) -> Result<Option<Config>, Error> {
    let mut it = args.iter();
    let command = match it.next().map(String::as_str) {
        Some("-h" | "--help" | "help") => return Ok(None),
        Some(c @ ("manifest" | "ref" | "run")) => c.to_string(),
        Some(other) => return Err(args_error(format!("unknown command {other}"))),
        None => return Err(args_error("no command given")),
    };
    let mut config = Config {
        command,
        list: None,
        device: Device::Tiffsep,
        dpis: vec![72, 300],
        page_box: PageBox::Media,
        annots: Annots::Print,
        aa: 1,
        simulate: false,
        profiles: None,
        cache: None,
        inputs: None,
        jobs: 4,
        gs: PathBuf::from(manifest::DEFAULT_GS),
        timeout: 300,
        rebuild: false,
        max_mpx: MAX_MPX,
        gs_memory: crate::cache::GS_MEMORY,
        side_memory: SIDE_MEMORY,
        stand_memory: crate::cache::STAND_MEMORY,
        whole: false,
        spool_max: run::SPOOL_MAX,
        resume: false,
        cache_hi: None,
        cache_max: crate::cache::CACHE_MAX,
        no_cache: false,
        side: None,
        engine: None,
        out: None,
        write: false,
        cellar: None,
    };
    let manifest_only = config.command == "manifest";
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| args_error(format!("a value is needed after {name}")))
        };
        let number = |name: &str, text: String| {
            text.parse::<u64>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| args_error(format!("{name}: '{text}' is not a positive integer")))
        };
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--gs" => config.gs = PathBuf::from(value(arg)?),
            "--write" if manifest_only => config.write = true,
            "--cellar" if manifest_only => config.cellar = Some(PathBuf::from(value(arg)?)),
            "--list" if !manifest_only => config.list = Some(PathBuf::from(value(arg)?)),
            "--device" if !manifest_only => {
                let text = value(arg)?;
                config.device =
                    Device::parse(&text).ok_or_else(|| args_error(format!("device '{text}'")))?;
            }
            "--dpi" if !manifest_only => {
                let text = value(arg)?;
                config.dpis = text
                    .split(',')
                    .map(|d| {
                        number("--dpi", d.trim().to_string())
                            .and_then(|n| u32::try_from(n).map_err(|_| args_error("--dpi")))
                    })
                    .collect::<Result<_, _>>()?;
                let mut unique = config.dpis.clone();
                unique.sort_unstable();
                unique.dedup();
                if unique.len() != config.dpis.len() {
                    return Err(args_error("--dpi: repeated"));
                }
            }
            "--box" if !manifest_only => {
                let text = value(arg)?;
                config.page_box =
                    PageBox::parse(&text).ok_or_else(|| args_error(format!("box '{text}'")))?;
            }
            "--annots" if !manifest_only => {
                let text = value(arg)?;
                config.annots =
                    Annots::parse(&text).ok_or_else(|| args_error(format!("--annots «{text}»")))?;
            }
            "--aa" if !manifest_only => {
                config.aa =
                    u8::try_from(number(arg, value(arg)?)?).map_err(|_| args_error("--aa"))?;
            }
            "--simulate" if !manifest_only => config.simulate = true,
            "--profiles" if !manifest_only => config.profiles = Some(PathBuf::from(value(arg)?)),
            "--cache" if !manifest_only => config.cache = Some(PathBuf::from(value(arg)?)),
            "--inputs" if !manifest_only => config.inputs = Some(PathBuf::from(value(arg)?)),
            "--jobs" if !manifest_only => {
                config.jobs =
                    usize::try_from(number(arg, value(arg)?)?).map_err(|_| args_error("--jobs"))?;
            }
            "--gs-timeout" if !manifest_only => config.timeout = number(arg, value(arg)?)?,
            "--rebuild" if !manifest_only => config.rebuild = true,
            "--max-mpx" if !manifest_only => config.max_mpx = number(arg, value(arg)?)?,
            "--gs-memory" if !manifest_only => {
                config.gs_memory = number(arg, value(arg)?)?.saturating_mul(1_000_000_000);
            }
            "--side-memory" if config.command == "run" => {
                config.side_memory = number(arg, value(arg)?)?.saturating_mul(1 << 30);
            }
            "--stand-memory" if config.command == "run" => {
                config.stand_memory = number(arg, value(arg)?)?.saturating_mul(1_000_000_000);
            }
            "--whole" if !manifest_only => config.whole = true,
            "--spool-max" if config.command == "run" => {
                config.spool_max = number(arg, value(arg)?)?.saturating_mul(1_000_000_000);
            }
            "--resume" if !manifest_only => config.resume = true,
            "--cache-hi" if !manifest_only => config.cache_hi = Some(PathBuf::from(value(arg)?)),
            "--cache-max" if !manifest_only => {
                config.cache_max = number(arg, value(arg)?)?.saturating_mul(1_000_000_000);
            }
            "--no-cache" if !manifest_only => config.no_cache = true,
            "--out" if !manifest_only => config.out = Some(PathBuf::from(value(arg)?)),
            "--side" if config.command == "run" => config.side = Some(value(arg)?),
            "--engine" if config.command == "run" => {
                config.engine = Some(PathBuf::from(value(arg)?));
            }
            other => return Err(args_error(format!("unknown argument {other}"))),
        }
    }
    if !manifest_only && config.list.is_none() {
        return Err(args_error("--list is needed"));
    }
    if config.command == "run" && config.side.is_none() {
        return Err(args_error("--side is needed"));
    }
    if config.resume && config.out.is_none() {
        return Err(args_error("--resume — with --out"));
    }
    Ok(Some(config))
}

/// Argument parsing and the run: what the binary `gsref` does, with the additional sides of the
/// caller. The side is chosen by `--side <name>` by [`Side::name`]; `preview` and `dir:R`. The
/// result is the exit code.
pub fn main(args: &[String], sides: &[&dyn Side]) -> u8 {
    let config = match parse(args) {
        Ok(Some(config)) => config,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("error: {}\n\n{USAGE}", e.message);
            return 2;
        }
    };
    let result = match config.command.as_str() {
        "manifest" => manifest_command(&config),
        _ => run_command(&config, sides),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {}", e.message);
            2
        }
    }
}

fn manifest_command(config: &Config) -> Result<u8, Error> {
    let with_hint = |e: Error| {
        Error::new(
            e.code,
            format!("{}\n\n{}", e.message, manifest::RESTORE_HINT),
        )
    };
    let actual = match &config.cellar {
        Some(cellar) => manifest::manifest_in_cellar(cellar),
        None => manifest::manifest(&config.gs),
    }
    .map_err(with_hint)?;
    if config.write {
        std::fs::write(manifest::EXPECTED_PATH, actual.text())
            .map_err(|e| Error::new("manifest", format!("{}: {e}", manifest::EXPECTED_PATH)))?;
        print!("{}", actual.text());
        return Ok(0);
    }
    let comparison = actual.compare(&manifest::expected()?);
    for line in &comparison.missing {
        println!("- {line}");
    }
    for line in &comparison.extra {
        println!("+ {line}");
    }
    for warning in &comparison.warnings {
        println!("warning: {warning}");
    }
    if comparison.matches() {
        println!("manifest matches: {}", actual.short());
        Ok(0)
    } else {
        eprintln!("{}", manifest::RESTORE_HINT);
        Ok(2)
    }
}

//
//
pub fn cache_root(explicit: Option<&Path>) -> Result<PathBuf, Error> {
    match (explicit, std::env::var_os("PDFE_GSREF_CACHE")) {
        (Some(path), _) => Ok(path.to_path_buf()),
        (None, Some(env)) if !env.is_empty() => Ok(PathBuf::from(env)),
        _ => Ok(main_checkout()?.join("corpus-private/gsref")),
    }
}

//
//
//
pub fn hi_root(explicit: Option<&Path>, cache: Option<&Path>) -> Result<PathBuf, Error> {
    match (explicit, std::env::var_os("PDFE_GSREF_HI_CACHE"), cache) {
        (Some(path), _, _) => Ok(path.to_path_buf()),
        (None, Some(env), _) if !env.is_empty() => Ok(PathBuf::from(env)),
        (None, _, Some(cache)) => Ok(cache.join("hi")),
        _ => Ok(main_checkout()?.join("corpus-private/gsref-hi")),
    }
}

//
pub fn inputs_root(explicit: Option<&Path>) -> Result<PathBuf, Error> {
    match explicit {
        Some(path) => Ok(path.to_path_buf()),
        None => Ok(main_checkout()?.join("corpus-private/gsref-inputs")),
    }
}

/// Directory of the main copy: `<git-common-dir>/..`.
pub fn main_checkout() -> Result<PathBuf, Error> {
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .map_err(|e| args_error(format!("git: {e}; give --cache and --inputs")))?;
    if !output.status.success() {
        return Err(args_error(
            "not in a git repository: give --cache and --inputs",
        ));
    }
    let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    common
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| args_error("the git folder has no parent"))
}

/// `target/release/ifpdf` of the workspace root (`git rev-parse --show-toplevel`).
fn default_engine() -> Result<PathBuf, Error> {
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| args_error(format!("git: {e}; give --engine")))?;
    if !output.status.success() {
        return Err(args_error("not in a git repository: give --engine"));
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()).join("target/release/ifpdf"))
}

/// Limits and settings of the run that change the result: name, value, 'default'. All go into the
/// header of `progress.jsonl` (continuing with other limits is an error, not a mixed report), the
/// non-default ones — into `report.json`.
fn settings(config: &Config, side: Option<&dyn Side>) -> Vec<(&'static str, Value, bool)> {
    let side: serde_json::Map<String, Value> = side
        .map(|s| s.settings())
        .unwrap_or_default()
        .into_iter()
        .map(|(name, value)| (name, Value::String(value)))
        .collect();
    vec![
        ("max_mpx", json!(config.max_mpx), config.max_mpx == MAX_MPX),
        (
            "side_memory",
            json!(config.side_memory),
            config.side_memory == SIDE_MEMORY,
        ),
        (
            "stand_memory",
            json!(config.stand_memory),
            config.stand_memory == crate::cache::STAND_MEMORY,
        ),
        (
            "gs_memory",
            json!(config.gs_memory),
            config.gs_memory == crate::cache::GS_MEMORY,
        ),
        (
            "spool_max",
            json!(config.spool_max),
            config.spool_max == run::SPOOL_MAX,
        ),
        ("gs_timeout", json!(config.timeout), config.timeout == 300),
        ("no_cache", json!(config.no_cache), !config.no_cache),
        ("side", Value::Object(side.clone()), side.is_empty()),
    ]
}

fn run_command(config: &Config, sides: &[&dyn Side]) -> Result<u8, Error> {
    let started = Instant::now();
    if !cfg!(target_os = "macos") {
        return Err(Error::new(
            "platform",
            "the gs reference is computed only on macOS",
        ));
    }
    let list = config.list.clone().unwrap_or_default();
    let text = std::fs::read_to_string(&list)
        .map_err(|e| args_error(format!("{}: {e}", list.display())))?;
    let rows = inputs::parse_list(&text, list.parent().unwrap_or(Path::new(".")))?;
    let profiles = config.profiles.as_deref().map(Profiles::load).transpose()?;
    let recipes: Vec<Recipe> = config
        .dpis
        .iter()
        .map(|&dpi| Recipe {
            device: config.device,
            dpi,
            page_box: config.page_box,
            annots: config.annots,
            aa: config.aa,
            simulate: config.simulate,
            profiles: profiles.clone(),
            // Map of the engine's non-embedded fonts: for plates always, for `png16m` — with the
            // side `preview` (the preview draws non-embedded fonts by it). Without it the keys of
            // `png16m` are the former ones.
            //
            fonts: config.device != Device::Png16m || config.side.as_deref() == Some("preview"),
            media: None,
            cid_font: None,
            symbol_fonts: Vec::new(),
            frame: crate::recipe::Frame::Recipe,
        })
        .collect();
    for recipe in &recipes {
        recipe.check()?;
    }
    let cache_root = cache_root(config.cache.as_deref())?;
    let inputs_dir = inputs_root(config.inputs.as_deref())?;
    let max_pixels = config.max_mpx.saturating_mul(1_000_000);
    let timeout = Duration::from_secs(config.timeout);
    enum SideSpec {
        Preview(PathBuf),
        Dir(PathBuf),
        /// Side of the caller.
        Given,
    }
    let given = config
        .side
        .as_deref()
        .and_then(|name| sides.iter().copied().find(|side| side.name() == name));
    let spec = match config.side.as_deref() {
        None => None,
        Some(_) if given.is_some() => Some(SideSpec::Given),
        Some("preview") => {
            let engine = match &config.engine {
                Some(p) => p.clone(),
                None => default_engine()?,
            };
            if !engine.is_file() {
                return Err(args_error(format!(
                    "no {}: build with `cargo build --release -p ifpdf` or give --engine",
                    engine.display()
                )));
            }
            Some(SideSpec::Preview(engine))
        }
        Some(other) => match other.strip_prefix("dir:") {
            Some(root) if !root.is_empty() => Some(SideSpec::Dir(PathBuf::from(root))),
            _ => {
                return Err(args_error(format!(
                    "--side '{other}': need preview, dir:R or the caller's side"
                )));
            }
        },
    };
    let cache = Cache::open(
        &cache_root,
        &config.gs,
        Options {
            timeout,
            rebuild: config.rebuild,
            max_pixels,
            gs_memory: config.gs_memory,
            hi_root: Some(hi_root(
                config.cache_hi.as_deref(),
                config.cache.as_deref(),
            )?),
            cache_max: config.cache_max,
            no_cache: config.no_cache,
            stand_memory: config.stand_memory,
        },
    )?;
    // Temporary directories of the preview — in the tmp of the cache.
    let owned: Option<Box<dyn Side>> = match spec {
        None | Some(SideSpec::Given) => None,
        Some(SideSpec::Preview(engine)) => Some(Box::new(Preview::new(
            engine,
            cache.root().join("tmp"),
            timeout,
            max_pixels,
        ))),
        Some(SideSpec::Dir(root)) => Some(Box::new(DirSide { root, max_pixels })),
    };
    let side: Option<&dyn Side> = match (owned.as_deref(), given) {
        (Some(side), _) => Some(side),
        (None, given) => given,
    };
    if let Some(side) = side {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        side.configure(&SideConfig {
            memory: config.side_memory,
            threads: (cores / config.jobs.max(1)).max(1),
        });
    }
    let store = Store::open(&inputs_dir)?;
    let thresholds = Thresholds::default();
    let side_name = side.map(|s| s.name());
    // The report directory — before the run: it holds the per-line results.
    let dir = match (config.resume, config.out.as_deref()) {
        (true, Some(out)) if out.is_dir() => out.to_path_buf(),
        _ => report::report_dir(
            config.out.as_deref(),
            cache.root(),
            side_name.as_deref().unwrap_or("ref"),
            config.device.name(),
        )?,
    };
    let settings = settings(config, side);
    let header = serde_json::json!({
        "format": crate::progress::FORMAT,
        "command": config.command,
        "side": side_name,
        "recipes": recipes.iter().map(Recipe::canonical).collect::<Vec<_>>(),
        "manifest": crate::hex(&cache.manifest().hash()),
        "settings": settings
            .iter()
            .map(|(name, value, _)| (name.to_string(), value.clone()))
            .collect::<serde_json::Map<_, _>>(),
    });
    let progress = Progress::open(&dir, &header, config.resume)?;
    if !progress.is_empty() {
        eprintln!("resume: tasks done {}", progress.len());
    }
    let plan = Plan {
        cache: &cache,
        store: &store,
        rows: &rows,
        recipes: &recipes,
        side,
        thresholds: &thresholds,
        jobs: config.jobs,
        progress: Some(&progress),
    };
    let stream = run::Stream {
        whole: config.whole,
        side_memory: config.side_memory,
        spool_max: config.spool_max,
        rebuild: config.rebuild,
    };
    let pages = run::execute_with(&plan, &stream)?;
    let stats = cache.stats();
    let meta = Meta {
        command: &config.command,
        side: side_name,
        manifest: cache.manifest().hash(),
        warnings: cache.warnings().to_vec(),
        recipes: &recipes,
        thresholds: &thresholds,
        settings: settings
            .into_iter()
            .filter(|(_, _, default)| !default)
            .map(|(name, value, _)| (name.to_string(), value))
            .collect(),
    };
    let timing = Timing {
        total: started.elapsed(),
        gs: stats.gs_time,
        gs_runs: stats.gs_runs,
        cache_hits: stats.hits,
    };
    report::write(&dir, &meta, &pages, &timing)?;
    for warning in cache.warnings() {
        eprintln!("warning: {warning}");
    }
    let verdicts: Vec<Option<Verdict>> = pages.iter().map(|p| p.verdict()).collect();
    let count = |v: Verdict| verdicts.iter().filter(|x| **x == Some(v)).count();
    let code = if config.command == "ref" {
        if count(Verdict::NoReference) > 0 {
            3
        } else {
            0
        }
    } else if count(Verdict::Divergence) + count(Verdict::SideRefusal) > 0 {
        1
    } else if count(Verdict::Review) > 0 {
        7
    } else if count(Verdict::NoReference) > 0 {
        3
    } else if count(Verdict::NotReady) > 0 {
        4
    } else if count(Verdict::Banded) > 0 {
        5
    } else if count(Verdict::Decision) > 0 {
        // 'By decision' is worse than 'by the standard': its check comes earlier; 7 and 8 are taken
        // by 'review' and 'checked against gs bands'.
        9
    } else if count(Verdict::Standard) > 0 {
        6
    } else if count(Verdict::Bands) > 0 {
        8
    } else {
        0
    };
    let mut line = format!("{}: страниц {}", dir.display(), pages.len());
    for verdict in Verdict::ALL {
        let n = count(verdict);
        if n > 0 {
            line.push_str(&format!(", {} {n}", verdict.russian()));
        }
    }
    // Line 'text by substitution': a page counter, does not change the result.
    let substituted = pages.iter().filter(|p| p.substituted()).count();
    if substituted > 0 {
        line.push_str(&format!(", текст подстановкой {substituted}"));
    }
    println!("{line}; код {code}");
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments() {
        assert!(parse(&strings(&["--help"])).unwrap().is_none());
        assert!(parse(&strings(&["ref"])).is_err());
        assert!(parse(&strings(&["run", "--list", "l"])).is_err());
        assert!(parse(&strings(&["ref", "--list", "l", "--side", "preview"])).is_err());
        assert!(parse(&strings(&["manifest", "--list", "l"])).is_err());
        assert!(parse(&strings(&["ref", "--list", "l", "--dpi", "72,72"])).is_err());
        assert!(parse(&strings(&["ref", "--list", "l", "--dpi", "0"])).is_err());
        assert!(parse(&strings(&["ref", "--list", "l", "--device", "x"])).is_err());
        let config = parse(&strings(&[
            "run", "--list", "l", "--device", "png16m", "--dpi", "72", "--box", "crop", "--annots",
            "none", "--aa", "4", "--side", "preview", "--jobs", "2",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(config.device, Device::Png16m);
        assert_eq!(config.dpis, [72]);
        assert_eq!(
            (config.page_box, config.annots, config.aa),
            (PageBox::Crop, Annots::None, 4)
        );
        assert_eq!(config.jobs, 2);
        let defaults = parse(&strings(&["ref", "--list", "l"])).unwrap().unwrap();
        assert_eq!(defaults.device, Device::Tiffsep);
        assert_eq!(defaults.dpis, [72, 300]);
    }
}
