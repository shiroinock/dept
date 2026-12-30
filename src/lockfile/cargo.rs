//! Cargo の Cargo.lock(version 4 まで)。
//!
//! Cargo.lock には、どれが直接の依存か、dev か build かが書かれていない。そこで隣の Cargo.toml と
//! ワークスペースの各メンバーの Cargo.toml を読み、そこに書かれた依存の版を Cargo.lock から引く。
//! メンバーの決め方と依存の書き方は Cargo に合わせてあり、`cargo` コマンドは呼ばない。
//!
//! optional の依存と target ごとの依存は、いまの環境で使うかどうかによらず数える
//! (Cargo.lock もすべての feature と target の分を持っている)。

use anyhow::{Context, Result, bail};
use semver::{Version, VersionReq};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use super::{DepKind, DirectDep, absolute_dir};

const MAX_LOCK_VERSION: u32 = 4;

/// Cargo.lock に書かれる crates.io の名前。git の index と sparse index の 2 通りがある
const CRATES_IO: [&str; 2] = [
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
];

#[derive(Deserialize)]
struct Lock {
    /// version 1 と 2 には欄が無い
    version: Option<u32>,
    #[serde(default)]
    package: Vec<LockedPackage>,
}

#[derive(Deserialize)]
struct LockedPackage {
    name: String,
    version: Version,
    /// path の依存とワークスペースのメンバーには無い
    source: Option<String>,
    /// `名前`、`名前 版`、`名前 版 (source)` のどれか。区別が付く範囲で短く書かれる
    #[serde(default)]
    dependencies: Vec<String>,
    /// `[replace]` で差し替えた先。元の crates.io の記録に付く
    replace: Option<String>,
}

type Deps = BTreeMap<String, Dep>;

#[derive(Deserialize)]
#[serde(from = "RawManifest")]
struct Manifest {
    package: Option<Package>,
    workspace: Option<Workspace>,
    /// いちばん上の依存の表と、target ごとの依存の表
    deps: Vec<DepTables>,
}

/// Cargo.toml に書かれたままの形。`flatten` でまとめると、エラーの行が分からなくなるので使わない。
#[derive(Deserialize)]
struct RawManifest {
    #[serde(alias = "project")]
    package: Option<Package>,
    workspace: Option<Workspace>,
    #[serde(default)]
    dependencies: Deps,
    #[serde(default, rename = "dev-dependencies", alias = "dev_dependencies")]
    dev: Deps,
    #[serde(default, rename = "build-dependencies", alias = "build_dependencies")]
    build: Deps,
    #[serde(default)]
    target: BTreeMap<String, DepTables>,
}

impl From<RawManifest> for Manifest {
    fn from(raw: RawManifest) -> Self {
        let top = DepTables {
            dependencies: raw.dependencies,
            dev: raw.dev,
            build: raw.build,
        };
        Self {
            package: raw.package,
            workspace: raw.workspace,
            deps: std::iter::once(top)
                .chain(raw.target.into_values())
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct Package {
    name: String,
    /// 文字列か `{ workspace = true }`
    version: Option<toml::Value>,
    /// ワークスペースのルートの場所(ルートの外にあるメンバーが書く)
    workspace: Option<String>,
}

#[derive(Deserialize, Default)]
struct Workspace {
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    dependencies: Deps,
}

#[derive(Deserialize)]
struct DepTables {
    #[serde(default)]
    dependencies: Deps,
    // `_` の書き方は古いもので、edition 2024 より前なら使える
    #[serde(default, rename = "dev-dependencies", alias = "dev_dependencies")]
    dev: Deps,
    #[serde(default, rename = "build-dependencies", alias = "build_dependencies")]
    build: Deps,
}

#[derive(Deserialize, Clone)]
#[serde(
    untagged,
    expecting = "依存は、版の文字列か { version = \"…\" } のような表で書きます"
)]
enum Dep {
    Version(String),
    Table(DepTable),
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "kebab-case")]
struct DepTable {
    version: Option<String>,
    package: Option<String>,
    path: Option<String>,
    git: Option<String>,
    registry: Option<String>,
    registry_index: Option<String>,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    workspace: bool,
}

impl Dep {
    fn table(&self) -> DepTable {
        match self {
            Self::Version(v) => DepTable {
                version: Some(v.clone()),
                ..DepTable::default()
            },
            Self::Table(t) => t.clone(),
        }
    }
}

/// ワークスペースのルート。ワークスペースでなければ、そのパッケージのディレクトリ。
struct Root {
    dir: PathBuf,
    workspace: Option<Workspace>,
}

impl Root {
    /// `workspace = true` ならルートの指定を引く。path の基準になるディレクトリも一緒に返す。
    fn resolve<'a>(
        &'a self,
        member_dir: &'a Path,
        alias: &str,
        dep: &Dep,
    ) -> Result<(&'a Path, DepTable)> {
        let own = dep.table();
        if !own.workspace {
            return Ok((member_dir, own));
        }
        let inherited = self
            .workspace
            .as_ref()
            .and_then(|w| w.dependencies.get(alias))
            .with_context(|| {
                format!(
                    "{alias} は workspace = true ですが、ルートの [workspace.dependencies] にありません"
                )
            })?;
        let table = DepTable {
            // optional はメンバーの側に書く
            optional: own.optional,
            ..inherited.table()
        };
        Ok((&self.dir, table))
    }

    /// path の依存のうち、メンバーになるもの(ワークスペースの中にあるか、
    /// `package.workspace` でこのルートを指しているもの)。
    fn path_deps(&self, dir: &Path, manifest: &Manifest) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for table in &manifest.deps {
            for (alias, dep) in [&table.dependencies, &table.build, &table.dev]
                .into_iter()
                .flatten()
            {
                let (base, dep) = self.resolve(dir, alias, dep).with_context(|| {
                    format!("{} の依存を読めませんでした", manifest_path(dir).display())
                })?;
                let Some(path) = dep.path else {
                    continue;
                };
                let path = normalize(&base.join(path));
                // 取ってきていない git submodule などは、対象外の path として扱う
                if manifest_path(&path).is_file()
                    && (path.starts_with(&self.dir) || self.is_pointed_from(&path)?)
                {
                    out.push(path);
                }
            }
        }
        Ok(out)
    }

    fn is_pointed_from(&self, dir: &Path) -> Result<bool> {
        let manifest: Manifest = read_toml(&manifest_path(dir))?;
        Ok(manifest
            .package
            .and_then(|p| p.workspace)
            .is_some_and(|w| normalize(&dir.join(w)) == self.dir))
    }

    /// Cargo と同じく、`members` にそのまま(glob でなく)書かれたものは `exclude` より優先する。
    fn is_excluded(&self, dir: &Path) -> bool {
        let Some(ws) = &self.workspace else {
            return false;
        };
        let under = |list: &[String]| {
            list.iter()
                .any(|p| dir.starts_with(normalize(&self.dir.join(p))))
        };
        under(&ws.exclude) && !under(&ws.members)
    }
}

/// Cargo.lock を読み、警告(対象外の依存など)と一緒に直接依存を返す。
pub fn read(lock_path: &Path) -> Result<(Vec<DirectDep>, Vec<String>)> {
    let lock: Lock = read_toml(lock_path)?;
    if let Some(v) = lock.version.filter(|v| *v > MAX_LOCK_VERSION) {
        bail!(
            "{} の version {v} には対応していません({MAX_LOCK_VERSION} までに対応)",
            lock_path.display()
        );
    }

    let (root, members) = load_members(absolute_dir(lock_path)?)?;

    let mut found: BTreeMap<(String, String, String), DepKind> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();
    // 複数のメンバーにある同じ警告は 1 つにまとめる
    let mut warn = |w: String| {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    };
    for (dir, manifest) in &members {
        let Some(package) = &manifest.package else {
            continue;
        };
        let member = &package.name;
        let locked = lock.member(package);
        if locked.is_none() {
            warn(format!(
                "{member}: Cargo.lock にこのパッケージがないので、依存を数えません(Cargo.lock が古いかもしれません)"
            ));
        }
        for (alias, dep, kind) in manifest.deps.iter().flat_map(|t| {
            let of = |deps, kind| BTreeMap::iter(deps).map(move |(a, d)| (a, d, kind));
            of(&t.dependencies, DepKind::Prod)
                .chain(of(&t.build, DepKind::Build))
                .chain(of(&t.dev, DepKind::Dev))
        }) {
            let context = || format!("{} の依存を読めませんでした", manifest_path(dir).display());
            let (base, dep) = root.resolve(dir, alias, dep).with_context(context)?;
            let Some(locked) = locked else {
                continue;
            };
            if let Some(git) = &dep.git {
                warn(outside_registry(alias, git));
                continue;
            }
            if let Some(path) = &dep.path {
                // メンバーどうしの依存は、npm のワークスペースと同じく黙って外す
                if !members.contains_key(&normalize(&base.join(path))) {
                    warn(outside_registry(alias, path));
                }
                continue;
            }
            if let Some(registry) = dep.registry.as_ref().or(dep.registry_index.as_ref())
                && registry != "crates-io"
            {
                warn(other_registry(alias, registry));
                continue;
            }

            let name = dep.package.as_deref().unwrap_or(alias);
            let req = dep.version.as_deref().unwrap_or("*");
            let parsed = VersionReq::parse(req)
                .with_context(|| format!("{alias} の版の指定 {req:?} を解釈できません"))
                .with_context(context)?;
            match lock.pick(locked, name, &parsed) {
                Picked::One(LockedPackage {
                    replace: Some(to), ..
                }) => warn(outside_registry(alias, to)),
                Picked::One(p) => match p.source.as_deref() {
                    Some(s) if CRATES_IO.contains(&s) => {
                        let kind = if dep.optional && kind == DepKind::Prod {
                            DepKind::Optional
                        } else {
                            kind
                        };
                        let key = (alias.clone(), name.to_string(), p.version.to_string());
                        let k = found.entry(key).or_insert(kind);
                        *k = (*k).min(kind);
                    }
                    Some(s) if s.starts_with("registry+") || s.starts_with("sparse+") => {
                        warn(other_registry(alias, s));
                    }
                    // [patch] で差し替えられたもの
                    Some(s) => warn(outside_registry(alias, s)),
                    None => warn(outside_registry(alias, "path")),
                },
                Picked::None => warn(format!(
                    "{alias}: {member} の指定 {req:?} に合う {name} が Cargo.lock にありません(Cargo.lock が古いかもしれません)"
                )),
                Picked::Many(versions) => warn(format!(
                    "{alias}: {member} の指定 {req:?} に合う {name} が Cargo.lock に複数あり、どれか決められません({})",
                    versions.join(", ")
                )),
            }
        }
    }

    let deps = found
        .into_iter()
        .map(|((alias, name, version), kind)| DirectDep {
            alias,
            name,
            version,
            kind,
        })
        .collect();
    Ok((deps, warnings))
}

/// ワークスペースの各メンバーのディレクトリ。
pub fn member_dirs(lock_path: &Path) -> Result<Vec<PathBuf>> {
    let (_, members) = load_members(absolute_dir(lock_path)?)?;
    Ok(members.into_keys().collect())
}

fn outside_registry(alias: &str, from: &str) -> String {
    format!("{alias}: レジストリ以外から入れている依存は対象外です({from})")
}

fn other_registry(alias: &str, registry: &str) -> String {
    format!("{alias}: crates.io 以外のレジストリの依存は対象外です({registry})")
}

enum Picked<'a> {
    One(&'a LockedPackage),
    None,
    Many(Vec<String>),
}

impl Lock {
    /// メンバー自身の記録。source が無く、名前(同じ名前が複数あれば版も)が同じもの。
    fn member(&self, package: &Package) -> Option<&LockedPackage> {
        let same: Vec<_> = self
            .package
            .iter()
            .filter(|p| p.source.is_none() && p.name == package.name)
            .collect();
        match same.as_slice() {
            [one] => Some(one),
            _ => {
                let version = package.version.as_ref()?.as_str()?;
                same.into_iter().find(|p| p.version.to_string() == version)
            }
        }
    }

    /// `member` が使っている `name` のうち、`req` に合うものを選ぶ。
    ///
    /// Cargo.lock の全体ではなくメンバーの `dependencies` から探すので、ほかの crate が
    /// 間接に使っている版と取り違えない。
    fn pick(&self, member: &LockedPackage, name: &str, req: &VersionReq) -> Picked<'_> {
        let mut hits: Vec<&LockedPackage> = self
            .package
            .iter()
            .filter(|p| p.name == name && req.matches(&p.version))
            .filter(|p| member.dependencies.iter().any(|d| p.is(d)))
            .collect();
        // 同じ crate を git や path からも入れているとき、レジストリの指定に当たるのは crates.io のもの
        if hits.len() > 1 && hits.iter().any(|p| p.is_crates_io()) {
            hits.retain(|p| p.is_crates_io());
        }
        match hits.as_slice() {
            [] => Picked::None,
            [one] => Picked::One(one),
            many => Picked::Many(many.iter().map(|p| p.version.to_string()).collect()),
        }
    }
}

impl LockedPackage {
    fn is_crates_io(&self) -> bool {
        self.source
            .as_deref()
            .is_some_and(|s| CRATES_IO.contains(&s))
    }

    /// `dependencies` の 1 項目が、このパッケージを指しているか。
    fn is(&self, dependency: &str) -> bool {
        let mut parts = dependency.splitn(3, ' ');
        if parts.next() != Some(self.name.as_str()) {
            return false;
        }
        if parts.next().is_some_and(|v| v != self.version.to_string()) {
            return false;
        }
        match parts.next() {
            None => true,
            Some(s) => {
                // git のコミット(`#` の後ろ)は `dependencies` の側には書かれない
                let source = self.source.as_deref().unwrap_or_default();
                let source = source.split('#').next().unwrap_or_default();
                s.trim_matches(['(', ')']) == source
            }
        }
    }
}

type Members = BTreeMap<PathBuf, Manifest>;

/// ルートの Cargo.toml から、ワークスペースのメンバーをすべて読む。
///
/// `members` に書かれたもののほかに、メンバーの path の依存でワークスペースの中にあるものも
/// メンバーになる(Cargo と同じ)。
fn load_members(dir: PathBuf) -> Result<(Root, Members)> {
    let mut manifest: Manifest = read_toml(&manifest_path(&dir))?;
    let root = Root {
        workspace: manifest.workspace.take(),
        dir,
    };
    let Some(ws) = &root.workspace else {
        if manifest.package.is_none() {
            bail!(
                "{} に [package] も [workspace] もありません",
                manifest_path(&root.dir).display()
            );
        }
        let members = BTreeMap::from([(root.dir.clone(), manifest)]);
        return Ok((root, members));
    };

    let mut queue = Vec::new();
    for pattern in &ws.members {
        queue.extend(expand(&root.dir, pattern)?);
    }
    // 見つけたメンバーの path の依存を後ろに足しながら、先頭から順に見ていく
    let mut members = Members::new();
    let mut next = Some((root.dir.clone(), manifest));
    let mut i = 0;
    loop {
        if let Some((dir, manifest)) = next.take() {
            queue.extend(root.path_deps(&dir, &manifest)?);
            members.insert(dir, manifest);
        }
        let Some(dir) = queue.get(i).cloned() else {
            break;
        };
        i += 1;
        if !members.contains_key(&dir) && !root.is_excluded(&dir) {
            let manifest = read_toml(&manifest_path(&dir))?;
            next = Some((dir, manifest));
        }
    }
    Ok((root, members))
}

/// `members` の 1 項目を、実際のディレクトリに広げる。
fn expand(root: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    let full = format!(
        "{}/{pattern}",
        glob::Pattern::escape(&root.to_string_lossy())
    );
    let context = || format!("[workspace] の members の {pattern:?} を読めませんでした");
    let mut dirs = Vec::new();
    for path in glob::glob(&full).with_context(context)? {
        let path = path.with_context(context)?;
        // glob は crate でないファイルやディレクトリにも当たる
        if manifest_path(&path).is_file() {
            dirs.push(normalize(&path));
        }
    }
    // glob でなければ、無いことが読むときのエラーで分かるようにそのまま返す
    if dirs.is_empty() && !pattern.contains(['*', '?', '[']) {
        dirs.push(normalize(&root.join(pattern)));
    }
    Ok(dirs)
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("Cargo.toml")
}

/// `.` と `..` を、シンボリックリンクをたどらずに片付ける(Cargo と同じ)。
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn read_toml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("{} を読めませんでした", path.display()))?;
    toml::from_str(&text).with_context(|| format!("{} を解析できませんでした", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CRATES: &str = "registry+https://github.com/rust-lang/crates.io-index";

    /// (マニフェスト上の名前, crate 名, 版, 種類)
    type Row = (String, String, String, DepKind);

    /// テストごとの一時ディレクトリ。終わったら消す
    struct Project(PathBuf);

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("dept-cargo-{}-{n}", std::process::id()));
            for (name, text) in files {
                let path = dir.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(dir)
        }

        fn read(&self) -> Result<(Vec<DirectDep>, Vec<String>)> {
            read(&self.0.join("Cargo.lock"))
        }

        fn deps(&self) -> (Vec<Row>, Vec<String>) {
            let (deps, warnings) = self.read().unwrap();
            let deps = deps
                .into_iter()
                .map(|d| (d.alias, d.name, d.version, d.kind))
                .collect();
            (deps, warnings)
        }

        fn error(&self) -> String {
            format!("{:#}", self.read().unwrap_err())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn row(alias: &str, name: &str, version: &str, kind: DepKind) -> Row {
        (alias.into(), name.into(), version.into(), kind)
    }

    /// (名前, 版, source, dependencies)から Cargo.lock を作る。source が空なら書かない
    fn lock(packages: &[(&str, &str, &str, &[&str])]) -> String {
        let mut s = String::from("version = 4\n");
        for (name, version, source, deps) in packages {
            s += &format!("\n[[package]]\nname = {name:?}\nversion = {version:?}\n");
            if !source.is_empty() {
                s += &format!("source = {source:?}\n");
            }
            s += &format!("dependencies = {deps:?}\n");
        }
        s
    }

    #[test]
    fn reads_direct_deps_of_a_package() {
        let p = Project::new(&[
            (
                "Cargo.toml",
                r#"
[package]
name = "app"
version = "0.1.0"

[dependencies]
serde = "1"
rand_old = { package = "rand", version = "0.7" }
rand = { version = "0.8", optional = true }

[dev-dependencies]
insta = "1"
serde = "1"

[build-dependencies]
cc = "1"

[target.'cfg(windows)'.dependencies]
winreg = "0.5"

[target.x86_64-unknown-linux-gnu.dev-dependencies]
nix = "0.29"
"#,
            ),
            (
                "Cargo.lock",
                &lock(&[
                    (
                        "app",
                        "0.1.0",
                        "",
                        &[
                            "cc",
                            "insta",
                            "nix",
                            "rand 0.7.3",
                            "rand 0.8.5",
                            "serde",
                            "winreg",
                        ],
                    ),
                    ("cc", "1.0.1", CRATES, &["jobserver"]),
                    ("insta", "1.2.0", CRATES, &[]),
                    ("jobserver", "0.1.0", CRATES, &[]), // 間接の依存
                    ("nix", "0.29.0", CRATES, &[]),
                    ("rand", "0.7.3", CRATES, &[]),
                    ("rand", "0.8.5", CRATES, &[]),
                    ("serde", "1.0.200", CRATES, &[]),
                    ("winreg", "0.5.1", "sparse+https://index.crates.io/", &[]),
                ]),
            ),
        ]);
        let (deps, warnings) = p.deps();
        assert_eq!(
            deps,
            vec![
                row("cc", "cc", "1.0.1", DepKind::Build),
                row("insta", "insta", "1.2.0", DepKind::Dev),
                row("nix", "nix", "0.29.0", DepKind::Dev),
                row("rand", "rand", "0.8.5", DepKind::Optional),
                row("rand_old", "rand", "0.7.3", DepKind::Prod),
                row("serde", "serde", "1.0.200", DepKind::Prod),
                row("winreg", "winreg", "0.5.1", DepKind::Prod),
            ]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn reads_members_of_a_workspace() {
        let member = |name: &str, deps: &str| {
            format!("[package]\nname = {name:?}\nversion.workspace = true\n\n{deps}")
        };
        let p = Project::new(&[
            (
                "Cargo.toml",
                r#"
[workspace]
members = ["crates/*", "tools/kept"]
exclude = ["crates/skipped", "tools"]

[workspace.package]
version = "0.1.0"

[workspace.dependencies]
serde = "1"
old_syn = { package = "syn", version = "1" }
a = { path = "crates/a" }
"#,
            ),
            (
                "crates/a/Cargo.toml",
                &member(
                    "a",
                    "[dependencies]\nserde.workspace = true\nsyn = \"2\"\ninner = { path = \"../../libs/inner\" }\n",
                ),
            ),
            (
                "crates/b/Cargo.toml",
                &member(
                    "b",
                    "[dependencies]\na.workspace = true\nold_syn = { workspace = true, optional = true }\n[dev-dependencies]\nserde = { workspace = true, features = [\"derive\"] }\n",
                ),
            ),
            (
                "crates/skipped/Cargo.toml",
                &member("skipped", "[dependencies]\nlog = \"0.4\"\n"),
            ),
            ("crates/README.md", "crate ではないファイル"),
            ("crates/docs/index.md", "crate ではないディレクトリ"),
            (
                "tools/kept/Cargo.toml",
                &member("kept", "[dependencies]\nanyhow = \"1\"\n"),
            ),
            // members には無いが、a の path の依存なのでメンバーになる
            (
                "libs/inner/Cargo.toml",
                &member("inner", "[dependencies]\nlibc = \"0.2\"\n"),
            ),
            (
                "Cargo.lock",
                &lock(&[
                    ("a", "0.1.0", "", &["inner", "serde", "syn 2.0.1"]),
                    ("anyhow", "1.0.0", CRATES, &[]),
                    ("b", "0.1.0", "", &["a", "serde", "syn 1.0.109"]),
                    ("inner", "0.1.0", "", &["libc"]),
                    ("kept", "0.1.0", "", &["anyhow"]),
                    ("libc", "0.2.1", CRATES, &[]),
                    ("serde", "1.0.200", CRATES, &[]),
                    ("syn", "1.0.109", CRATES, &[]),
                    ("syn", "2.0.1", CRATES, &[]),
                ]),
            ),
        ]);
        let (deps, warnings) = p.deps();
        assert_eq!(
            deps,
            vec![
                row("anyhow", "anyhow", "1.0.0", DepKind::Prod),
                row("libc", "libc", "0.2.1", DepKind::Prod),
                row("old_syn", "syn", "1.0.109", DepKind::Optional),
                row("serde", "serde", "1.0.200", DepKind::Prod),
                row("syn", "syn", "2.0.1", DepKind::Prod),
            ]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn skips_path_git_and_other_registries_with_warnings() {
        let git = "git+https://example.com/g?branch=main#0123abc";
        let p = Project::new(&[
            (
                "Cargo.toml",
                r#"
[package]
name = "app"
version = "0.1.0"

[dependencies]
local = { path = "../local", version = "1" }
g = { git = "https://example.com/g", branch = "main" }
g_published = { package = "g", version = "1" }
corp = { version = "1", registry = "corp" }
patched = "1"
"#,
            ),
            (
                "Cargo.lock",
                &lock(&[
                    (
                        "app",
                        "0.1.0",
                        "",
                        &[
                            "corp",
                            "g 1.0.0 (git+https://example.com/g?branch=main)",
                            "g 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)",
                            "local",
                            "patched",
                        ],
                    ),
                    (
                        "corp",
                        "1.0.0",
                        "registry+https://corp.example.com/index",
                        &[],
                    ),
                    ("g", "1.0.0", git, &[]),
                    ("g", "1.0.0", CRATES, &[]),
                    ("local", "1.0.0", "", &[]),
                    ("patched", "1.0.0", git, &[]),
                ]),
            ),
        ]);
        let (deps, warnings) = p.deps();
        assert_eq!(deps, vec![row("g_published", "g", "1.0.0", DepKind::Prod)]);
        let of: Vec<_> = warnings
            .iter()
            .map(|w| w.split(':').next().unwrap())
            .collect();
        assert_eq!(of, vec!["corp", "g", "local", "patched"], "{warnings:?}");
    }

    /// `[replace]` で差し替えたものは、元の crates.io の記録が残っていても数えない
    #[test]
    fn skips_replaced_packages() {
        let locked = lock(&[
            (
                "app",
                "0.1.0",
                "",
                &["log 0.4.22 (registry+https://github.com/rust-lang/crates.io-index)"],
            ),
            ("log", "0.4.22", "", &[]),
        ]) + &format!(
            "\n[[package]]\nname = \"log\"\nversion = \"0.4.22\"\nsource = {CRATES:?}\nreplace = \"log 0.4.22\"\n"
        );
        let p = Project::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlog = \"0.4\"\n\n[replace]\n\"log:0.4.22\" = { path = \"vendor/log\" }\n",
            ),
            ("Cargo.lock", &locked),
        ]);
        let (deps, warnings) = p.deps();
        assert!(deps.is_empty(), "{deps:?}");
        assert!(
            warnings.len() == 1 && warnings[0].starts_with("log:"),
            "{warnings:?}"
        );
    }

    #[test]
    fn warns_instead_of_guessing() {
        let p = Project::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nrand = \"0.8\"\nany = { package = \"rand\", version = \">=0.7\" }\nlog = \"0.5\"\n",
            ),
            (
                "Cargo.lock",
                &lock(&[
                    ("app", "0.1.0", "", &["log", "rand 0.8.5", "rand 0.9.0"]),
                    ("log", "0.4.1", CRATES, &[]),
                    // ほかの crate だけが使う版は候補にしない
                    ("rand", "0.7.3", CRATES, &[]),
                    ("rand", "0.8.5", CRATES, &[]),
                    ("rand", "0.9.0", CRATES, &[]),
                ]),
            ),
        ]);
        let (deps, warnings) = p.deps();
        assert_eq!(deps, vec![row("rand", "rand", "0.8.5", DepKind::Prod)]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("0.8.5, 0.9.0"), "{warnings:?}");
        assert!(warnings[1].starts_with("log: "), "{warnings:?}");
    }

    #[test]
    fn reads_old_lock_format() {
        // version 1 と 2 には version の欄が無く、dependencies は版と source まで書く
        let text = lock(&[
            (
                "app",
                "0.1.0",
                "",
                &["log 0.4.1 (registry+https://github.com/rust-lang/crates.io-index)"],
            ),
            ("log", "0.4.1", CRATES, &[]),
        ])
        .replace("version = 4\n", "");
        let p = Project::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\n[dependencies]\nlog = \"0.4\"\n",
            ),
            ("Cargo.lock", &text),
        ]);
        assert_eq!(p.deps().0, vec![row("log", "log", "0.4.1", DepKind::Prod)]);
    }

    #[test]
    fn broken_files_give_errors_that_name_the_file() {
        const APP: &str = "[package]\nname = \"app\"\n";
        let ok = lock(&[("app", "0.1.0", "", &[])]);
        // (Cargo.toml, Cargo.lock, エラーに含まれる文字)
        for (manifest, lock, expected) in [
            (
                "[package\n",
                ok.as_str(),
                "Cargo.toml を解析できませんでした",
            ),
            (APP, "[[package]\n", "Cargo.lock を解析できませんでした"),
            (APP, "version = 5\n", "version 5 には対応していません"),
            ("", ok.as_str(), "[package] も [workspace] もありません"),
            (
                "[package]\nname = \"app\"\n[dependencies]\nlog = 1\n",
                ok.as_str(),
                "line 4, column 7",
            ),
            (
                "[package]\nname = \"app\"\n[dependencies]\nlog = \"one\"\n",
                ok.as_str(),
                "版の指定 \"one\" を解釈できません",
            ),
            (
                "[package]\nname = \"app\"\n[dependencies]\nlog.workspace = true\n",
                ok.as_str(),
                "[workspace.dependencies] にありません",
            ),
            (
                "[workspace]\nmembers = [\"gone\"]\n",
                ok.as_str(),
                "gone/Cargo.toml を読めませんでした",
            ),
        ] {
            let p = Project::new(&[("Cargo.toml", manifest), ("Cargo.lock", lock)]);
            let e = p.error();
            assert!(e.contains(expected), "{expected}: {e}");
        }

        let p = Project::new(&[("Cargo.lock", &ok)]);
        assert!(p.error().contains("Cargo.toml を読めませんでした"));
    }

    #[test]
    fn warns_when_the_member_is_not_locked() {
        let p = Project::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"new\"\n[dependencies]\nlog = \"0.4\"\n",
            ),
            (
                "Cargo.lock",
                &lock(&[("app", "0.1.0", "", &[]), ("log", "0.4.1", CRATES, &[])]),
            ),
        ]);
        let (deps, warnings) = p.deps();
        assert!(deps.is_empty());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("new: "), "{warnings:?}");
    }
}
