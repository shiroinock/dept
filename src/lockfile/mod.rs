//! ロックファイルから直接依存と、解決済みのバージョンを読む。

mod cargo;
mod npm;
mod pnpm;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DepKind {
    Prod,
    Optional,
    /// Cargo の build-dependencies
    Build,
    Dev,
}

impl DepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prod => "prod",
            Self::Optional => "optional",
            Self::Build => "build",
            Self::Dev => "dev",
        }
    }
}

/// マニフェストに直接書かれていて、ロックファイルで解決済みのバージョンが分かる依存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectDep {
    /// マニフェスト上の名前(エイリアスならエイリアス名)
    pub alias: String,
    /// レジストリ上の実パッケージ名
    pub name: String,
    pub version: String,
    pub kind: DepKind,
}

/// 点数をまとめる単位。並びは、バッジやレポートに出す順。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Toolchain {
    Js,
    Rust,
}

impl Toolchain {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Js => "js",
            Self::Rust => "rust",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Npm,
    Pnpm,
    Cargo,
}

impl Format {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Pnpm, "pnpm-lock.yaml"),
        (Self::Npm, "package-lock.json"),
        (Self::Cargo, "Cargo.lock"),
    ];

    pub fn file_name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(f, _)| *f == self)
            .map(|(_, n)| *n)
            .unwrap_or_default()
    }

    pub fn toolchain(self) -> Toolchain {
        match self {
            Self::Npm | Self::Pnpm => Toolchain::Js,
            Self::Cargo => Toolchain::Rust,
        }
    }
}

pub struct Lockfile {
    pub path: PathBuf,
    pub format: Format,
    pub deps: Vec<DirectDep>,
    pub warnings: Vec<String>,
}

impl Lockfile {
    /// ロックファイルのあるディレクトリ(`.npmrc` などの設定を探す場所)。
    pub fn project_dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// このロックファイルで依存を数えている、ワークスペースの各メンバーのディレクトリ(絶対パス)。
    ///
    /// package-lock.json はルートの依存しか数えないので、メンバーがあっても入れない。
    pub fn members(&self) -> Result<Vec<PathBuf>> {
        match self.format {
            Format::Npm => Ok(Vec::new()),
            Format::Pnpm => {
                let dir = absolute_dir(&self.path)?;
                let importers = parse_file(&self.path, pnpm::importers)?;
                Ok(importers
                    .iter()
                    .map(|i| cargo::normalize(&dir.join(i)))
                    .collect())
            }
            Format::Cargo => cargo::member_dirs(&self.path),
        }
    }
}

/// ロックファイルのあるディレクトリの絶対パス。シンボリックリンクはたどらない。
pub fn absolute_dir(lock_path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(lock_path)
        .with_context(|| format!("{} の場所が分かりません", lock_path.display()))?;
    Ok(cargo::normalize(path.parent().unwrap_or(&path)))
}

/// ファイルならその名前から形式を決め、ディレクトリなら対応するロックファイルを探す。
///
/// JS のロックファイルと Cargo.lock が並んでいれば、JS のほうにする(Cargo.lock に対応する前からの動きを変えない)。
pub fn find(path: &Path) -> Result<(PathBuf, Format)> {
    if path.is_dir() {
        let mut found: Vec<_> = Format::ALL
            .iter()
            .map(|(f, name)| (path.join(name), *f))
            .filter(|(p, _)| p.is_file())
            .collect();
        if found.len() > 1 {
            found.retain(|(_, f)| *f != Format::Cargo);
        }
        return match found.as_slice() {
            [one] => Ok(one.clone()),
            [] => bail!(
                "{} に対応するロックファイルがありません({})",
                path.display(),
                Format::ALL.map(|(_, n)| n).join(", ")
            ),
            _ => bail!(
                "{} にロックファイルが複数あります。どれを使うかファイルで指定してください",
                path.display()
            ),
        };
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    Format::ALL
        .iter()
        .find(|(_, n)| *n == name)
        .map(|(f, _)| (path.to_path_buf(), *f))
        .with_context(|| format!("{} は対応していないファイルです", path.display()))
}

pub fn read(path: &Path) -> Result<Lockfile> {
    let dir = path.is_dir();
    let (path, format) = find(path)?;
    let (deps, mut warnings) = match format {
        Format::Npm => parse_file(&path, npm::parse)?,
        Format::Pnpm => parse_file(&path, pnpm::parse)?,
        // 隣の Cargo.toml も読むので、ファイルの場所を渡す
        Format::Cargo => cargo::read(&path)?,
    };
    let cargo = path.with_file_name(Format::Cargo.file_name());
    if dir && format != Format::Cargo && cargo.is_file() {
        warnings.push(format!(
            "{} は読んでいません。調べるには、このファイルを指定してください",
            cargo.display()
        ));
    }
    Ok(Lockfile {
        path,
        format,
        deps,
        warnings,
    })
}

fn parse_file<T>(path: &Path, parse: fn(&str) -> Result<T>) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("{} を読めませんでした", path.display()))?;
    parse(&text).with_context(|| format!("{} を解析できませんでした", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// JS のロックファイルの隣に Cargo.lock があっても、これまでどおり JS のほうを読み、読まなかったことを知らせる
    #[test]
    fn a_cargo_lock_next_to_a_js_lockfile_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("dept-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write("Cargo.lock", "version = 4\n");
        assert_eq!(find(&dir).unwrap().1, Format::Cargo);

        write(
            "package-lock.json",
            r#"{"lockfileVersion": 3, "packages": {"": {}}}"#,
        );
        let both = read(&dir).unwrap();
        assert_eq!(both.format, Format::Npm);
        assert!(
            both.warnings.len() == 1 && both.warnings[0].contains("Cargo.lock"),
            "{:?}",
            both.warnings
        );
        // ファイルを指定したときは、それを選んだと分かっているので知らせない
        let one = read(&dir.join("package-lock.json")).unwrap();
        assert!(one.warnings.is_empty(), "{:?}", one.warnings);

        write("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
        assert!(find(&dir).is_err(), "JS のものが 2 つあれば、選んでもらう");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
