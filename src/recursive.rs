//! 1 つのリポジトリにある複数のロックファイルを、別々に点数にする(`--recursive`)。
//!
//! ツールチェーンごとに合計する。ツールチェーンをまたいだ合計は出さない。

use anyhow::{Result, bail};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::badge::{self, Segment};
use crate::lockfile::{self, Lockfile, Toolchain};
use crate::score::{Lag, Weights};
use crate::{Cli, Report, discover, report};

/// `--recursive` のときの JSON。
#[derive(Serialize)]
pub struct Recursive {
    /// 1 つのロックファイルの JSON(この欄が無い)と見分けるための欄。いつも `recursive`
    pub mode: &'static str,
    pub weights: Weights,
    /// 調べられなかった依存と、読めなかったロックファイルの数
    pub errors: usize,
    /// ツールチェーンごとの合計。1 つも読めなかったツールチェーンは入れない
    pub toolchains: Vec<Total>,
    pub lockfiles: Vec<Scored>,
    pub failed: Vec<Failed>,
}

#[derive(Serialize)]
pub struct Total {
    pub toolchain: Toolchain,
    pub total: u64,
    pub lag: Lag,
    pub packages: usize,
    pub outdated: usize,
    /// 調べられなかった依存の数。読めなかったロックファイルは入れない
    pub errors: usize,
    pub libyear: f64,
    /// 合計したロックファイルの数
    pub lockfiles: usize,
}

#[derive(Serialize)]
pub struct Scored {
    /// 渡したディレクトリからの相対パス
    pub path: String,
    pub toolchain: Toolchain,
    #[serde(flatten)]
    pub report: Report,
}

/// 読めなかったロックファイル。
#[derive(Serialize)]
pub struct Failed {
    pub path: String,
    pub error: String,
}

impl Recursive {
    fn new(weights: Weights, lockfiles: Vec<Scored>, failed: Vec<Failed>) -> Self {
        let mut totals: BTreeMap<Toolchain, Total> = BTreeMap::new();
        for l in &lockfiles {
            let r = &l.report;
            let t = totals.entry(l.toolchain).or_insert(Total {
                toolchain: l.toolchain,
                total: 0,
                lag: Lag::default(),
                packages: 0,
                outdated: 0,
                errors: 0,
                libyear: 0.0,
                lockfiles: 0,
            });
            t.total += r.total;
            t.lag = t.lag + r.lag;
            t.packages += r.packages;
            t.outdated += r.outdated;
            t.errors += r.errors;
            t.libyear += r.libyear;
            t.lockfiles += 1;
        }
        let toolchains: Vec<Total> = totals.into_values().collect();
        Self {
            mode: "recursive",
            weights,
            errors: toolchains.iter().map(|t| t.errors).sum::<usize>() + failed.len(),
            toolchains,
            lockfiles,
            failed,
        }
    }
}

pub fn run(cli: &Cli) -> Result<ExitCode> {
    let found = discover::lockfiles(&cli.path, &cli.exclude)?;
    for w in &found.warnings {
        eprintln!("warning: {w}");
    }
    let (locks, failed) = read_all(cli, found.lockfiles)?;
    for f in &failed {
        eprintln!("warning: {}: {}", f.path, f.error);
    }
    if locks.is_empty() {
        bail!("見つかったロックファイルを 1 つも読めませんでした");
    }

    let fetcher = cli.fetcher();
    let mut scored = Vec::new();
    for (path, lock) in locks {
        for w in &lock.warnings {
            eprintln!("warning: {path}: {w}");
        }
        let toolchain = lock.format.toolchain();
        let report = crate::score_lockfile(cli, &fetcher, lock);
        for w in report.error_messages() {
            eprintln!("warning: {path}: {w}");
        }
        scored.push(Scored {
            path,
            toolchain,
            report,
        });
    }
    let result = Recursive::new(cli.weights, scored, failed);

    if let Some(path) = &cli.badge {
        let segments: Vec<Segment> = result
            .toolchains
            .iter()
            .map(|t| Segment {
                name: t.toolchain.as_str(),
                score: t.total,
            })
            .collect();
        let svg = badge::render(&cli.badge_label, &segments, cli.badge_colors);
        crate::write(path, &svg)?;
    }
    if let Some(path) = &cli.report {
        crate::write(path, &report::recursive_markdown(&result))?;
    }
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        print(cli, &result);
    }

    let mut code = ExitCode::SUCCESS;
    if let Some(limit) = cli.fail_over {
        for t in result.toolchains.iter().filter(|t| t.total > limit) {
            eprintln!(
                "dept: {} の合計スコア {} が上限 {limit} を超えています",
                t.toolchain.as_str(),
                t.total
            );
            code = ExitCode::from(2);
        }
    }
    Ok(code)
}

/// 読めたロックファイル(相対パスと中身)と、読めなかったもの
type ReadAll = (Vec<(String, Lockfile)>, Vec<Failed>);

/// 見つけたロックファイルを読む。上のロックファイルに含まれるものは、二重に数えないよう除く。
fn read_all(cli: &Cli, mut paths: Vec<PathBuf>) -> Result<ReadAll> {
    // 含む側を先に読むよう、浅いものから見る
    paths.sort_by_cached_key(|p| (p.components().count(), p.clone()));
    let mut locks: Vec<(PathBuf, Lockfile)> = Vec::new();
    let mut failed = Vec::new();
    // (ツールチェーン, メンバーのディレクトリ)→ それを含むロックファイル
    let mut covered: BTreeMap<(Toolchain, PathBuf), PathBuf> = BTreeMap::new();
    for rel in paths {
        let path = cli.path.join(&rel);
        let (_, format) = lockfile::find(&path)?;
        let dir = lockfile::absolute_dir(&path)?;
        if let Some(by) = covered.get(&(format.toolchain(), dir.clone())) {
            eprintln!(
                "warning: {} は数えません。このディレクトリの依存は {} に含まれています",
                rel.display(),
                by.display()
            );
            continue;
        }
        let read = lockfile::read(&path).and_then(|l| Ok((l.members()?, l)));
        match read {
            Ok((members, lock)) => {
                for member in members.into_iter().filter(|m| *m != dir) {
                    covered
                        .entry((format.toolchain(), member))
                        .or_insert_with(|| rel.clone());
                }
                locks.push((rel, lock));
            }
            Err(e) => failed.push(Failed {
                path: rel.display().to_string(),
                error: format!("{e:#}"),
            }),
        }
    }
    locks.sort_by(|a, b| a.0.cmp(&b.0));
    failed.sort_by(|a, b| a.path.cmp(&b.path));
    let locks = locks
        .into_iter()
        .map(|(p, l)| (p.display().to_string(), l))
        .collect();
    Ok((locks, failed))
}

/// ロックファイルごとの表に続けて、ツールチェーンごとの合計を 1 行ずつ出す。
fn print(cli: &Cli, result: &Recursive) {
    for l in &result.lockfiles {
        println!("== {} ==", l.path);
        crate::print_table(&l.report, cli.all, cli.top);
        println!();
    }
    let w = result.weights;
    for t in &result.toolchains {
        println!(
            "{} total: {}  (major {} × {} + minor {} × {} + patch {} × {}), {} / {} packages outdated, {:.1} libyears",
            t.toolchain.as_str(),
            t.total,
            t.lag.major,
            w.major,
            t.lag.minor,
            w.minor,
            t.lag.patch,
            w.patch,
            t.outdated,
            t.packages,
            t.libyear
        );
    }
}
