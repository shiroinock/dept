mod badge;
mod crates_io;
mod discover;
mod fetch;
mod lockfile;
mod npm;
mod recursive;
mod registry;
mod report;
mod score;

use anyhow::{Context, Result};
use clap::Parser;
use semver::Version;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use badge::{Segment, Thresholds};
use fetch::Fetcher;
use lockfile::{DepKind, DirectDep, Format, Lockfile};
use npm::NpmConfig;
use registry::Releases;
use score::{Lag, Weights};

/// 依存ライブラリが最新版からどれだけ遅れているかをスコアにする。
///
/// 現在のバージョンから最新の安定版までに出たリリースを major / minor / patch に分けて数え、
/// 重み(既定 30 / 3 / 1)を掛けて足し合わせる。0.x の minor 上げは major として数える。
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// ロックファイル(pnpm-lock.yaml / package-lock.json / Cargo.lock)か、それを含むディレクトリ
    #[arg(default_value = ".")]
    path: PathBuf,

    /// ディレクトリの下にあるロックファイルを全部見つけて、1 つずつ点数にする。
    /// git のリポジトリなら、git で管理しているファイルだけを見る
    #[arg(long)]
    recursive: bool,

    /// --recursive で外すロックファイル(渡したディレクトリからの相対パスの glob。何度でも書ける)
    #[arg(long, value_name = "GLOB", requires = "recursive")]
    exclude: Vec<glob::Pattern>,

    /// 重み(MAJOR,MINOR,PATCH)
    #[arg(long, default_value = "30,3,1")]
    weights: Weights,

    /// devDependencies(Cargo では dev-dependencies)を除く
    #[arg(long)]
    prod: bool,

    /// 結果を JSON で出す
    #[arg(long)]
    json: bool,

    /// 最新の依存も表に出す
    #[arg(long)]
    all: bool,

    /// 表に出す件数の上限
    #[arg(long)]
    top: Option<usize>,

    /// 合計スコアがこの値を超えたら終了コード 2 で終わる。--recursive では、どれか 1 つのツールチェーンの合計で見る
    #[arg(long, value_name = "N")]
    fail_over: Option<u64>,

    /// README に貼るバッジ(SVG)をこのファイルに書く
    #[arg(long, value_name = "FILE")]
    badge: Option<PathBuf>,

    /// どの依存がどれだけ遅れているかの Markdown のレポートをこのファイルに書く
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,

    /// バッジの左側の文字
    #[arg(long, default_value = "dept", requires = "badge")]
    badge_label: String,

    /// バッジの色の境目(GREEN,YELLOW)。GREEN 以下は緑、YELLOW 以下は黄、それより上は赤
    #[arg(long, default_value = "100,500", requires = "badge")]
    badge_colors: Thresholds,

    /// レジストリへ同時に送るリクエスト数
    #[arg(long, default_value_t = 8)]
    concurrency: usize,

    /// キャッシュの有効期間(時間)
    #[arg(long, default_value_t = 12)]
    cache_ttl: u64,

    /// キャッシュだけを使い、ネットワークに出ない(期限切れのキャッシュも使う)
    #[arg(long)]
    offline: bool,

    /// キャッシュを使わない
    #[arg(long, conflicts_with = "offline")]
    no_cache: bool,
}

#[derive(Serialize)]
struct Row {
    name: String,
    package: String,
    kind: DepKind,
    current: String,
    latest: Option<String>,
    lag: Lag,
    score: u64,
    libyear: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct Report {
    lockfile: String,
    format: &'static str,
    weights: Weights,
    total: u64,
    lag: Lag,
    packages: usize,
    outdated: usize,
    /// レジストリのエラーなどで調べられなかった依存の数。合計スコアには入っていない
    errors: usize,
    libyear: f64,
    rows: Vec<Row>,
}

impl Cli {
    fn fetcher(&self) -> Fetcher {
        let cache_dir = if self.no_cache {
            None
        } else {
            fetch::default_cache_dir()
        };
        Fetcher::new(
            cache_dir,
            Duration::from_secs(self.cache_ttl * 3600),
            self.offline,
        )
    }
}

impl Report {
    /// 調べられなかった依存と、そのわけ
    fn error_messages(&self) -> impl Iterator<Item = String> {
        self.rows
            .iter()
            .filter_map(|r| Some(format!("{}: {}", r.name, r.error.as_ref()?)))
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("dept: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    if cli.recursive {
        return recursive::run(&cli);
    }
    let lock = lockfile::read(&cli.path)?;
    for w in &lock.warnings {
        eprintln!("warning: {w}");
    }
    let toolchain = lock.format.toolchain();
    let report = score_lockfile(&cli, &cli.fetcher(), lock);
    for w in report.error_messages() {
        eprintln!("warning: {w}");
    }

    if let Some(path) = &cli.badge {
        let svg = badge::render(
            &cli.badge_label,
            &[Segment {
                name: toolchain.as_str(),
                score: report.total,
            }],
            cli.badge_colors,
        );
        write(path, &svg)?;
    }

    if let Some(path) = &cli.report {
        write(path, &report::markdown(&report))?;
    }

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_table(&report, cli.all, cli.top);
    }

    Ok(match cli.fail_over {
        Some(limit) if report.total > limit => {
            eprintln!(
                "dept: 合計スコア {} が上限 {limit} を超えています",
                report.total
            );
            ExitCode::from(2)
        }
        _ => ExitCode::SUCCESS,
    })
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("{} に書けません", path.display()))
}

/// 1 つのロックファイルの直接依存を、レジストリと比べて点数にする。
fn score_lockfile(cli: &Cli, fetcher: &Fetcher, mut lock: Lockfile) -> Report {
    if cli.prod {
        lock.deps.retain(|d| d.kind != DepKind::Dev);
    }
    let sources = Sources {
        fetcher,
        registry: match lock.format {
            Format::Npm | Format::Pnpm => Registry::Npm(NpmConfig::load(lock.project_dir())),
            Format::Cargo => Registry::CratesIo,
        },
    };
    let mut rows = evaluate_all(&sources, &lock.deps, cli.weights, cli.concurrency.max(1));
    rows.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.current.cmp(&b.current))
    });

    Report {
        lockfile: lock.path.display().to_string(),
        format: lock.format.file_name(),
        weights: cli.weights,
        total: rows.iter().map(|r| r.score).sum(),
        lag: rows.iter().fold(Lag::default(), |acc, r| acc + r.lag),
        packages: rows.len(),
        outdated: rows.iter().filter(|r| r.score > 0).count(),
        errors: rows.iter().filter(|r| r.error.is_some()).count(),
        // 空の f64 の合計が -0.0 にならないよう、正のゼロから足す。
        libyear: rows
            .iter()
            .filter_map(|r| r.libyear)
            .fold(0.0, |a, b| a + b),
        rows,
    }
}

/// リリース一覧の取り先。
struct Sources<'a> {
    fetcher: &'a Fetcher,
    registry: Registry,
}

enum Registry {
    Npm(NpmConfig),
    CratesIo,
}

impl Sources<'_> {
    fn releases(&self, dep: &DirectDep) -> Result<Option<Releases>> {
        match &self.registry {
            Registry::Npm(cfg) => npm::releases(self.fetcher, cfg, &dep.name),
            Registry::CratesIo => crates_io::releases(self.fetcher, &dep.name),
        }
    }
}

fn evaluate_all(sources: &Sources, deps: &[DirectDep], w: Weights, workers: usize) -> Vec<Row> {
    let next = AtomicUsize::new(0);
    let rows = Mutex::new(Vec::with_capacity(deps.len()));
    std::thread::scope(|s| {
        for _ in 0..workers.min(deps.len().max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(dep) = deps.get(i) else { break };
                    let row = evaluate(sources, dep, w);
                    rows.lock().unwrap().push(row);
                }
            });
        }
    });
    rows.into_inner().unwrap()
}

fn evaluate(sources: &Sources, dep: &DirectDep, w: Weights) -> Row {
    let mut row = Row {
        name: dep.alias.clone(),
        package: dep.name.clone(),
        kind: dep.kind,
        current: dep.version.clone(),
        latest: None,
        lag: Lag::default(),
        score: 0,
        libyear: None,
        error: None,
    };
    let current = match Version::parse(&dep.version) {
        Ok(v) => v,
        Err(e) => {
            row.error = Some(format!("バージョン {} を解釈できません: {e}", dep.version));
            return row;
        }
    };
    let pkg = match sources.releases(dep) {
        Ok(Some(p)) => p,
        Ok(None) => {
            row.error = Some("レジストリにパッケージが見つかりません".into());
            return row;
        }
        Err(e) => {
            row.error = Some(format!("{e:#}"));
            return row;
        }
    };
    compare(&mut row, &current, &pkg, w);
    row
}

/// リリースの一覧と比べて、行の最新版・遅れ・libyear を埋める。
fn compare(row: &mut Row, current: &Version, pkg: &Releases, w: Weights) {
    let parsed: Vec<(Version, Option<&str>)> = pkg
        .versions
        .iter()
        .filter_map(|r| {
            Version::parse(&r.version)
                .ok()
                .map(|v| (v, r.published.as_deref()))
        })
        .collect();
    let releases: Vec<Version> = pkg
        .versions
        .iter()
        .filter(|r| !r.yanked)
        .filter_map(|r| Version::parse(&r.version).ok())
        .collect();
    let default = pkg.default.as_deref().and_then(|d| Version::parse(d).ok());
    let Some(target) = score::pick_target(default.as_ref(), &releases) else {
        row.error = Some("安定版のリリースがありません".into());
        return;
    };

    row.lag = score::lag(current, &target, &releases);
    row.score = row.lag.score(w);
    row.libyear = libyear(&parsed, current, &target);
    row.latest = Some(target.to_string());
}

/// 現在のバージョンと最新版の公開日の差(年)。どちらかの公開日が不明なら None。
fn libyear(parsed: &[(Version, Option<&str>)], current: &Version, target: &Version) -> Option<f64> {
    let published = |v: &Version| {
        parsed
            .iter()
            .find(|(pv, _)| pv == v)
            .and_then(|(_, p)| *p)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
    };
    let days = (published(target)? - published(current)?).num_seconds() as f64 / 86_400.0;
    Some((days / 365.25).max(0.0))
}

fn print_table(report: &Report, all: bool, top: Option<usize>) {
    let shown: Vec<&Row> = report
        .rows
        .iter()
        .filter(|r| all || r.score > 0)
        .take(top.unwrap_or(usize::MAX))
        .collect();

    if !shown.is_empty() {
        let headers = [
            "SCORE", "PACKAGE", "CURRENT", "LATEST", "MAJ", "MIN", "PAT", "LIBYEAR", "KIND",
        ];
        let cells: Vec<[String; 9]> = shown
            .iter()
            .map(|r| {
                let name = if r.name == r.package {
                    r.name.clone()
                } else {
                    format!("{} ({})", r.name, r.package)
                };
                [
                    r.score.to_string(),
                    name,
                    r.current.clone(),
                    r.latest.clone().unwrap_or_else(|| "?".into()),
                    r.lag.major.to_string(),
                    r.lag.minor.to_string(),
                    r.lag.patch.to_string(),
                    r.libyear
                        .map(|y| format!("{y:.1}"))
                        .unwrap_or_else(|| "-".into()),
                    r.kind.as_str().to_string(),
                ]
            })
            .collect();
        let mut widths = headers.map(str::len);
        for row in &cells {
            for (w, c) in widths.iter_mut().zip(row) {
                *w = (*w).max(c.chars().count());
            }
        }
        // 数値の列は右寄せ
        let right = [true, false, false, false, true, true, true, true, false];
        let line = |row: &[String]| {
            row.iter()
                .zip(widths)
                .zip(right)
                .map(|((c, w), r)| {
                    if r {
                        format!("{c:>w$}")
                    } else {
                        format!("{c:<w$}")
                    }
                })
                .collect::<Vec<_>>()
                .join("  ")
                .trim_end()
                .to_string()
        };
        println!("{}", line(&headers.map(String::from)));
        for row in &cells {
            println!("{}", line(row));
        }
        println!();
    }

    let w = report.weights;
    println!(
        "total: {}  (major {} × {} + minor {} × {} + patch {} × {})",
        report.total,
        report.lag.major,
        w.major,
        report.lag.minor,
        w.minor,
        report.lag.patch,
        w.patch
    );
    println!(
        "{} / {} packages outdated, {:.1} libyears",
        report.outdated, report.packages, report.libyear
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use registry::Release;

    /// (版, 公開日, yank されたか)の一覧と `current` を比べた行
    fn compared(current: &str, versions: &[(&str, &str, bool)]) -> Row {
        let mut row = Row {
            name: "x".into(),
            package: "x".into(),
            kind: DepKind::Prod,
            current: current.into(),
            latest: None,
            lag: Lag::default(),
            score: 0,
            libyear: None,
            error: None,
        };
        let pkg = Releases {
            default: None,
            versions: versions
                .iter()
                .map(|(version, day, yanked)| Release {
                    version: version.to_string(),
                    published: Some(format!("{day}T00:00:00Z")),
                    yanked: *yanked,
                })
                .collect(),
        };
        let current = Version::parse(current).unwrap();
        compare(&mut row, &current, &pkg, Weights::default());
        row
    }

    #[test]
    fn yanked_releases_are_not_counted() {
        let row = compared(
            "1.0.0",
            &[
                ("1.0.0", "2024-01-01", false),
                ("1.0.1", "2024-02-01", true),
                ("1.1.0", "2025-01-01", false),
                ("2.0.0", "2025-06-01", true),
            ],
        );
        assert_eq!(row.latest.as_deref(), Some("1.1.0"));
        assert_eq!((row.lag.major, row.lag.minor, row.lag.patch), (0, 1, 0));
    }

    #[test]
    fn current_version_may_be_yanked() {
        let row = compared(
            "1.0.1",
            &[
                ("1.0.0", "2023-01-01", false),
                ("1.0.1", "2024-01-01", true),
                ("1.0.2", "2025-01-01", false),
            ],
        );
        assert_eq!(row.latest.as_deref(), Some("1.0.2"));
        assert_eq!(row.score, 1);
        // 公開日は yank された版からも引ける(2024 年は 366 日)
        let years = row.libyear.unwrap();
        assert!((years - 366.0 / 365.25).abs() < 1e-9, "{years}");
    }

    #[test]
    fn scores_a_crate_from_the_index() {
        let index = r#"{"vers":"0.2.0","yanked":false,"pubtime":"2024-01-01T00:00:00Z"}
{"vers":"0.2.1","yanked":false,"pubtime":"2024-02-01T00:00:00Z"}
{"vers":"0.3.0-rc.1","yanked":false,"pubtime":"2024-03-01T00:00:00Z"}
{"vers":"0.3.0","yanked":true,"pubtime":"2024-03-02T00:00:00Z"}
{"vers":"0.3.1","yanked":false,"pubtime":"2024-04-01T00:00:00Z"}
{"vers":"0.4.0+spec-1.1.0","yanked":false}
{"vers":"1.0.0-beta.1","yanked":false,"pubtime":"2025-01-01T00:00:00Z"}
"#;
        let mut row = compared("0.2.0", &[]);
        row.error = None;
        let current = Version::parse("0.2.0").unwrap();
        let pkg = crates_io::parse(index).unwrap();
        compare(&mut row, &current, &pkg, Weights::default());
        // 0.2.1(p) 0.3.1(M) 0.4.0(M)。prerelease と yank された版は数えない
        assert_eq!(row.latest.as_deref(), Some("0.4.0+spec-1.1.0"));
        assert_eq!((row.lag.major, row.lag.minor, row.lag.patch), (2, 0, 1));
        assert_eq!(row.score, 61);
        // 最新版の公開日が無いので出さない
        assert!(row.libyear.is_none());
    }

    #[test]
    fn all_yanked_is_an_error() {
        let row = compared("1.0.0", &[("1.0.0", "2024-01-01", true)]);
        assert!(row.latest.is_none());
        assert!(row.error.is_some());
    }
}
