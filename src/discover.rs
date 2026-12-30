//! ディレクトリの下にあるロックファイルを探す(`--recursive`)。
//!
//! git のリポジトリなら、git で管理しているファイルだけを見る。git が無いかリポジトリでなければ
//! ディレクトリをたどる。どちらでもシンボリックリンクはたどらない。

use anyhow::{Context, Result, bail};
use glob::{MatchOptions, Pattern};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::lockfile::Format;

/// たどるときに中を見ないディレクトリ
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", ".git"];

/// `*` と `?` は `/` に当たらない(`**` は当たる)
const GLOB: MatchOptions = MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

#[derive(Default)]
pub struct Found {
    /// `dir` からの相対パス
    pub lockfiles: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

/// `dir` の下のロックファイルのうち、`exclude` に当たらないもの。
pub fn lockfiles(dir: &Path, exclude: &[Pattern]) -> Result<Found> {
    if !dir.is_dir() {
        bail!(
            "--recursive にはディレクトリを渡してください: {}",
            dir.display()
        );
    }
    let mut warnings = Vec::new();
    let tracked = tracked(dir)?;
    let all = match &tracked {
        Some(files) => files.clone(),
        None => {
            let mut files = BTreeSet::new();
            walk(dir, Path::new(""), &mut files, &mut warnings)?;
            files
        }
    };

    for pattern in exclude {
        if !all.iter().any(|p| matches(pattern, p)) {
            warnings.push(format!(
                "--exclude {pattern} に当たるロックファイルがありません"
            ));
        }
    }
    let any = !all.is_empty();
    let lockfiles: Vec<_> = all
        .into_iter()
        .filter(|p| {
            let excluded = exclude.iter().any(|e| matches(e, p));
            if excluded && p.to_str().is_none() {
                // 全部外れて Found を返せないときにも知らせる。
                eprintln!(
                    "warning: {}: UTF-8 でないバイトを U+FFFD に置き換えて照合し、--exclude で外しました",
                    p.display()
                );
            }
            !excluded
        })
        .collect();
    if lockfiles.is_empty() {
        let why = if any {
            "(見つかったものは、すべて --exclude で外れました)"
        } else if tracked.is_some() {
            "(git で管理しているファイルだけを見ています)"
        } else {
            ""
        };
        bail!(
            "{} の下に対応するロックファイルがありません{why}。対応しているファイル:{}",
            dir.display(),
            Format::ALL.map(|(_, n)| n).join(", ")
        );
    }
    Ok(Found {
        lockfiles,
        warnings,
    })
}

/// `matches_path_with` は UTF-8 でないパスにいつも当たらないので、警告や結果に出すのと同じ、
/// 読めないバイトを U+FFFD に置き換えた文字列に当てる。
fn matches(pattern: &Pattern, path: &Path) -> bool {
    pattern.matches_with(&path.to_string_lossy(), GLOB)
}

fn is_lockfile(path: &Path) -> bool {
    Format::ALL
        .iter()
        .any(|(_, name)| path.file_name().is_some_and(|n| n == *name))
}

/// git で管理しているロックファイル。git が無いか、リポジトリでなければ None。
fn tracked(dir: &Path) -> Result<Option<BTreeSet<PathBuf>>> {
    let output = Command::new("git")
        // 調べるだけのリポジトリの設定から、コマンドを動かさせない
        .args(["-c", "core.fsmonitor=false"])
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "-z"])
        // エラーの文を見分けるので、翻訳させない
        .env("LC_ALL", "C")
        .output();
    let output = match output {
        Ok(o) => o,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("git を動かせませんでした"),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository") {
            return Ok(None);
        }
        // 持ち主が違うリポジトリなど。管理していないファイルまで読まないよう、たどらずに止める
        bail!("git ls-files が失敗しました: {}", stderr.trim());
    }
    Ok(Some(
        output
            .stdout
            .split(|b| *b == 0)
            .map(path_from_git)
            .filter(|p| is_lockfile(p) && in_worktree(dir, p))
            .collect(),
    ))
}

/// git の一覧にある `rel` が、作業ツリーにファイルとしてあるか。あるかどうか分からなければ true。
///
/// 消したファイルとシンボリックリンクは除く。途中のディレクトリがリンクに置き換わっていれば、
/// その先はリポジトリの中のものではないので、上から 1 段ずつ見る(`dir` そのものはリンクでもよい)。
fn in_worktree(dir: &Path, rel: &Path) -> bool {
    let mut path = dir.to_path_buf();
    let mut names = rel.components().peekable();
    while let Some(name) = names.next() {
        path.push(name);
        let last = names.peek().is_none();
        match path.symlink_metadata() {
            Ok(m) if last && m.is_file() => {}
            Ok(m) if !last && m.is_dir() => {}
            Ok(_) => return false,
            // 作業ツリーで消したもの(NotADirectory は、途中のディレクトリをファイルに置き換えたとき)。
            // 読めなかったのではなく、いまのリポジトリに無いので、数えない
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return false;
            }
            // 権限の誤りなど。黙って外すとスコアが低く出るので、残しておいて、読むときの失敗として数える
            Err(_) => return true,
        }
    }
    true
}

/// UTF-8 でない名前のディレクトリの下も読めるよう、バイト列のまま扱う。
#[cfg(unix)]
fn path_from_git(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(bytes).into()
}

#[cfg(not(unix))]
fn path_from_git(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).as_ref().into()
}

/// `root` の下の `rel` をたどる。
fn walk(
    root: &Path,
    rel: &Path,
    files: &mut BTreeSet<PathBuf>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let dir = root.join(rel);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        // 途中に読めないディレクトリがあっても、ほかは調べる
        Err(e) if !rel.as_os_str().is_empty() => {
            warnings.push(format!("{} を読めませんでした: {e}", rel.display()));
            return Ok(());
        }
        Err(e) => return Err(e).with_context(|| format!("{} を読めませんでした", dir.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("{} を読めませんでした", dir.display()))?;
        let name = entry.file_name();
        let path = rel.join(&name);
        // シンボリックリンクは、リンクのまま(ファイルでもディレクトリでもない)
        let kind = entry
            .file_type()
            .with_context(|| format!("{} を読めませんでした", path.display()))?;
        if kind.is_dir() {
            if !SKIP_DIRS.iter().any(|s| name == *s) {
                walk(root, &path, files, warnings)?;
            }
        } else if kind.is_file() && is_lockfile(&path) {
            files.insert(path);
        }
    }
    Ok(())
}
