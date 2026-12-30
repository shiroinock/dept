//! `--recursive` を、本物のコマンドで確かめる。
//!
//! レジストリの応答はキャッシュに置いておき、`--offline` で動かすのでネットワークは使わない。

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// テストごとの一時ディレクトリ。終わったら消す
struct Project(PathBuf);

struct Output {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Project {
    fn new(files: &[(&str, String)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dept-recursive-{}-{n}", std::process::id()));
        let project = Self(dir);
        for (name, text) in files {
            project.write(name, text);
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn write(&self, name: &str, text: &str) {
        write(&self.root().join(name), text);
    }

    fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    /// `score` 点になる(patch が `score` 回出ている)パッケージをキャッシュに置く。
    fn release(&self, registry: &str, name: &str, score: u64) {
        let versions: Vec<_> = (0..=score)
            .map(|i| json!({"version": format!("1.0.{i}"), "published": null}))
            .collect();
        let path = format!("cache/dept/v2/{registry}/{name}.json");
        write(
            &self.0.join(path),
            &json!({"default": null, "versions": versions}).to_string(),
        );
    }

    /// `path` は渡すパス(リポジトリからの相対)
    fn dept(&self, path: &str, args: &[&str]) -> Output {
        let out = Command::new(env!("CARGO_BIN_EXE_dept"))
            .arg(self.root().join(path))
            .arg("--offline")
            .args(args)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("HOME", &self.0)
            .env_remove("npm_config_registry")
            .output()
            .unwrap();
        Output {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    }

    fn json(&self, path: &str, args: &[&str]) -> Value {
        let out = self.dept(path, &[args, &["--json"]].concat());
        serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", out.stderr))
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    /// バッジとレポートの書き先
    fn out(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const NPM: &str = "npm/registry.npmjs.org";
const CRATES: &str = "cargo/index.crates.io";

/// `importers` のそれぞれが `name` 1.0.0 を使う pnpm-lock.yaml
fn pnpm(importers: &[(&str, &str)]) -> String {
    let mut s = String::from("lockfileVersion: '9.0'\nimporters:\n");
    for (path, name) in importers {
        s += &format!(
            "  {path}:\n    dependencies:\n      {name}:\n        specifier: ^1.0.0\n        version: 1.0.0\n"
        );
    }
    s
}

fn npm(name: &str) -> String {
    json!({"lockfileVersion": 3, "packages": {
        "": {"dependencies": {name: "^1.0.0"}},
        format!("node_modules/{name}"): {"version": "1.0.0"},
    }})
    .to_string()
}

fn manifest(package: &str, dep: &str) -> String {
    format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n[dependencies]\n{dep} = \"1\"\n")
}

/// `members`(パッケージ名, 依存)のそれぞれが 1.0.0 を使う Cargo.lock
fn cargo(members: &[(&str, &str)]) -> String {
    let mut s = String::from("version = 4\n");
    for (package, dep) in members {
        s += &format!(
            "[[package]]\nname = \"{package}\"\nversion = \"0.1.0\"\ndependencies = [\"{dep}\"]\n\
             [[package]]\nname = \"{dep}\"\nversion = \"1.0.0\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
        );
    }
    s
}

/// ルートに pnpm-lock.yaml(78 点)、src-tauri に Cargo.lock(133 点)
fn tauri() -> Project {
    let p = Project::new(&[
        ("pnpm-lock.yaml", pnpm(&[(".", "left")])),
        ("src-tauri/Cargo.toml", manifest("app", "right")),
        ("src-tauri/Cargo.lock", cargo(&[("app", "right")])),
    ]);
    p.release(NPM, "left", 78);
    p.release(CRATES, "right", 133);
    p
}

fn totals(v: &Value) -> Vec<(&str, u64)> {
    v["toolchains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["toolchain"].as_str().unwrap(),
                t["total"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn paths(v: &Value) -> Vec<&str> {
    v["lockfiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["path"].as_str().unwrap())
        .collect()
}

/// バッジの、色の付いた区切りの数(左側の文字の `#555` を除く)
fn segments(svg: &str) -> usize {
    svg.matches("<rect x=").count()
}

#[test]
fn toolchains_match_each_lockfile_alone() {
    let p = tauri();
    let svg = p.out("b.svg");
    let all = p.json("", &["--recursive", "--badge", &svg]);
    let js = p.json("pnpm-lock.yaml", &[]);
    let rust = p.json("src-tauri/Cargo.lock", &[]);
    assert_eq!(totals(&all), [("js", 78), ("rust", 133)]);
    assert_eq!((&js["total"], &rust["total"]), (&json!(78), &json!(133)));
    assert_eq!(all["mode"], "recursive");
    assert!(js.get("mode").is_none(), "{js}");

    // 中身は、単独で渡したときの JSON に相対パスとツールチェーンを足したもの
    for (i, alone) in [js, rust].iter().enumerate() {
        for (key, value) in alone.as_object().unwrap() {
            assert_eq!(&all["lockfiles"][i][key], value, "{key}");
        }
    }

    let svg = p.read("b.svg");
    assert_eq!(segments(&svg), 2, "{svg}");
    assert!(
        svg.contains("<title>dept: js 78, rust 133</title>"),
        "{svg}"
    );
}

#[test]
fn table_has_headings_and_one_line_per_toolchain() {
    let out = tauri().dept("", &["--recursive"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let at = |s: &str| {
        out.stdout
            .find(s)
            .unwrap_or_else(|| panic!("{s}: {}", out.stdout))
    };
    let order = [
        at("== pnpm-lock.yaml =="),
        at("\ntotal: 78 "),
        at("== src-tauri/Cargo.lock =="),
        at("\ntotal: 133 "),
        at("\njs total: 78 "),
        at("\nrust total: 133 "),
    ];
    assert!(order.is_sorted(), "{}", out.stdout);
    assert!(
        !out.stdout.contains("211"),
        "またいだ合計は出さない: {}",
        out.stdout
    );
}

#[test]
fn same_toolchain_is_summed_into_one_segment() {
    let p = Project::new(&[
        ("a/pnpm-lock.yaml", pnpm(&[(".", "left")])),
        ("b/pnpm-lock.yaml", pnpm(&[(".", "other")])),
    ]);
    p.release(NPM, "left", 78);
    p.release(NPM, "other", 5);
    let (all, one) = (p.out("all.svg"), p.out("one.svg"));
    let v = p.json("", &["--recursive", "--badge", &all]);
    assert_eq!(totals(&v), [("js", 83)]);
    let svg = p.read("all.svg");
    assert_eq!(segments(&svg), 1, "{svg}");
    assert!(svg.contains("<title>dept: 83</title>"), "{svg}");

    // 1 つだけなら、--recursive を付けないバッジと同じ
    p.dept("a", &["--badge", &one]);
    p.dept("a", &["--recursive", "--badge", &all]);
    assert_eq!(p.read("all.svg"), p.read("one.svg"));
}

#[test]
fn excluded_lockfiles_appear_nowhere() {
    let p = tauri();
    p.write("spikes/x/package-lock.json", &npm("spike"));
    p.release(NPM, "spike", 1000);
    assert_eq!(paths(&p.json("", &["--recursive"])).len(), 3);

    let (svg, md) = (p.out("b.svg"), p.out("r.md"));
    let args = [
        "--recursive",
        "--exclude",
        "spikes/**",
        "--badge",
        &svg,
        "--report",
        &md,
    ];
    let table = p.dept("", &args);
    let v = p.json("", &args);
    assert_eq!(totals(&v), [("js", 78), ("rust", 133)]);
    let texts = [
        table.stdout,
        table.stderr,
        v.to_string(),
        p.read("b.svg"),
        p.read("r.md"),
    ];
    for text in &texts {
        assert!(!text.contains("spike") && !text.contains("1078"), "{text}");
    }
}

#[test]
fn unused_exclude_is_warned() {
    let p = tauri();
    // `*` は `/` をまたがない
    let args = [
        "--recursive",
        "--exclude",
        "spike/**",
        "--exclude",
        "*.lock",
        "--exclude",
        "src-tauri/*",
    ];
    let out = p.dept("", &args);
    assert_eq!(out.code, 0);
    assert!(
        out.stderr.contains("--exclude spike/** に当たる"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("--exclude *.lock に当たる"),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains("src-tauri"), "{}", out.stderr);
    assert!(!out.stdout.contains("rust"), "{}", out.stdout);
    // --recursive が無ければ使えない
    assert_eq!(p.dept("", &["--exclude", "x"]).code, 2);
}

#[test]
fn git_repository_reads_tracked_files_only() {
    let p = tauri();
    p.write("node_modules/x/package-lock.json", "壊れている");
    p.write("untracked/package-lock.json", "壊れている");
    p.git(&["init", "-q"]);
    p.git(&["add", "pnpm-lock.yaml", "src-tauri"]);
    let v = p.json("", &["--recursive"]);
    assert_eq!(paths(&v), ["pnpm-lock.yaml", "src-tauri/Cargo.lock"]);
    assert_eq!(v["errors"], 0, "{v}");
    // リポジトリの途中のディレクトリからでも、そこからの相対パスで見る
    assert_eq!(
        paths(&p.json("src-tauri", &["--recursive"])),
        ["Cargo.lock"]
    );

    let none = p.dept("untracked", &["--recursive"]);
    assert_eq!(none.code, 1);
    assert!(
        none.stderr.contains("git で管理しているファイルだけ"),
        "{}",
        none.stderr
    );
}

#[test]
fn directory_walk_skips_dependencies_and_builds() {
    let p = tauri();
    for dir in ["node_modules/x", "a/target/x", ".git/x"] {
        p.write(&format!("{dir}/package-lock.json"), "壊れている");
    }
    let v = p.json("", &["--recursive"]);
    assert_eq!(paths(&v), ["pnpm-lock.yaml", "src-tauri/Cargo.lock"]);
    assert_eq!(v["errors"], 0, "{v}");
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    use std::os::unix::fs::symlink;
    let p = tauri();
    symlink("src-tauri", p.root().join("linked")).unwrap();
    std::fs::create_dir(p.root().join("b")).unwrap();
    symlink("../pnpm-lock.yaml", p.root().join("b/pnpm-lock.yaml")).unwrap();
    let want = ["pnpm-lock.yaml", "src-tauri/Cargo.lock"];
    assert_eq!(paths(&p.json("", &["--recursive"])), want);
    p.git(&["init", "-q"]);
    p.git(&["add", "."]);
    assert_eq!(paths(&p.json("", &["--recursive"])), want);
}

/// git が知っているパスの途中のディレクトリを、あとからシンボリックリンクに置き換えたもの。
/// リンクの先は、リポジトリの外かもしれない
#[cfg(unix)]
#[test]
fn a_tracked_directory_replaced_by_a_symlink_is_not_read() {
    use std::os::unix::fs::symlink;
    let p = tauri();
    p.write("apps/web/package-lock.json", &npm("inside"));
    p.git(&["init", "-q"]);
    p.git(&["add", "."]);
    // リンクの下に、もう 1 段ディレクトリがあっても同じ
    for (link, target) in [("apps/web", "outside"), ("apps", "outside")] {
        write(&p.0.join("outside/package-lock.json"), &npm("outside"));
        write(&p.0.join("outside/web/package-lock.json"), &npm("outside"));
        std::fs::remove_dir_all(p.root().join(link)).unwrap();
        symlink(p.0.join(target), p.root().join(link)).unwrap();
        let v = p.json("", &["--recursive"]);
        assert_eq!(
            paths(&v),
            ["pnpm-lock.yaml", "src-tauri/Cargo.lock"],
            "{link}"
        );
        // 作業ツリーで消したファイルと同じ扱い(git もそう見る)
        assert_eq!(v["errors"], 0, "{v}");
        std::fs::remove_file(p.root().join(link)).unwrap();
        p.write("apps/web/package-lock.json", &npm("inside"));
    }
}

/// 調べられなかったものを黙って外すと、低すぎるスコアのバッジを置いてしまう
#[cfg(unix)]
#[test]
fn a_tracked_lockfile_without_permission_is_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let p = tauri();
    p.write("secret/package-lock.json", &npm("left"));
    p.git(&["init", "-q"]);
    p.git(&["add", "."]);
    let secret = p.root().join("secret");
    let chmod = |mode| {
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    chmod(0o000);
    if secret.join("package-lock.json").symlink_metadata().is_ok() {
        eprintln!("root では権限の誤りを起こせないので、確かめていません");
        return;
    }
    let out = p.dept("", &["--recursive", "--json"]);
    let excluded = p.dept("", &["--recursive", "--json", "--exclude", "secret/**"]);
    // 失敗しても、一時ディレクトリを消せるように戻しておく
    chmod(0o755);

    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["errors"], 1, "{v}");
    assert_eq!(v["failed"][0]["path"], "secret/package-lock.json");
    assert!(
        out.stderr.contains("warning: secret/package-lock.json: ")
            && out.stderr.contains("Permission denied"),
        "{}",
        out.stderr
    );
    assert_eq!(totals(&v), [("js", 78), ("rust", 133)]);

    // 外したものは、読めなくても数えない
    let v: Value = serde_json::from_str(&excluded.stdout).unwrap();
    assert_eq!(v["errors"], 0, "{v}");
    assert_eq!(excluded.stderr, "");
}

/// 作業ツリーで消したものは、読めなかったのではなく、もう無いもの。数えも、知らせもしない
#[test]
fn deleted_tracked_lockfiles_are_not_errors() {
    let p = tauri();
    p.write("a/package-lock.json", &npm("left"));
    p.write("b/package-lock.json", &npm("left"));
    p.write("c/package-lock.json", &npm("left"));
    p.git(&["init", "-q"]);
    p.git(&["add", "."]);
    std::fs::remove_file(p.root().join("a/package-lock.json")).unwrap();
    std::fs::remove_dir_all(p.root().join("b")).unwrap();
    // ディレクトリを、同じ名前のファイルに置き換えた
    std::fs::remove_dir_all(p.root().join("c")).unwrap();
    p.write("c", "");
    let out = p.dept("", &["--recursive", "--json"]);
    assert_eq!(out.stderr, "");
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(paths(&v), ["pnpm-lock.yaml", "src-tauri/Cargo.lock"]);
    assert_eq!(v["errors"], 0, "{v}");
}

#[cfg(target_os = "linux")]
#[test]
fn excluding_a_name_that_is_not_utf8_is_warned() {
    use std::os::unix::ffi::OsStrExt;
    let p = tauri();
    let bad = std::ffi::OsStr::from_bytes(b"old-\xff");
    write(&p.root().join(bad).join("package-lock.json"), &npm("left"));
    let shown = "old-\u{fffd}/package-lock.json";
    p.write(shown, &npm("left"));

    let out = p.dept("", &["--recursive", "--json", "--exclude", shown]);
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(paths(&v), ["pnpm-lock.yaml", "src-tauri/Cargo.lock"]);
    assert_eq!(
        out.stderr,
        format!(
            "warning: {shown}: UTF-8 でないバイトを U+FFFD に置き換えて照合し、--exclude で外しました\n"
        )
    );
}

/// macOS のファイルシステムは、UTF-8 でない名前を作らせない
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_directories_can_be_excluded() {
    use std::os::unix::ffi::OsStrExt;
    let p = tauri();
    let bad = std::ffi::OsStr::from_bytes(b"old-\xff");
    write(&p.root().join(bad).join("package-lock.json"), &npm("left"));
    // ディレクトリをたどったときと、git の一覧から読んだとき
    for git in [false, true] {
        if git {
            p.git(&["init", "-q"]);
            p.git(&["add", "."]);
        }
        let all = p.json("", &["--recursive"]);
        let shown = "old-\u{fffd}/package-lock.json";
        assert!(paths(&all).contains(&shown), "{all}");
        // 2 つめは、dept が出したパスをそのまま写したもの
        for glob in ["old-*/**", shown] {
            let out = p.dept("", &["--recursive", "--json", "--exclude", glob]);
            assert!(
                out.stderr.contains(&format!("warning: {shown}: ")),
                "{glob}"
            );
            let v: Value = serde_json::from_str(&out.stdout).unwrap();
            assert_eq!(
                paths(&v),
                ["pnpm-lock.yaml", "src-tauri/Cargo.lock"],
                "{glob}"
            );
        }
    }
}

#[test]
fn workspace_members_are_counted_once() {
    let workspace = "[workspace]\nmembers = [\"crates/*\"]\n";
    let p = Project::new(&[
        ("Cargo.toml", workspace.into()),
        ("Cargo.lock", cargo(&[("a", "left"), ("b", "right")])),
        ("crates/a/Cargo.toml", manifest("a", "left")),
        // ワークスペースに入る前のものが残っている。Cargo は読まない
        ("crates/a/Cargo.lock", cargo(&[("a", "left")])),
        ("crates/b/Cargo.toml", manifest("b", "right")),
        // メンバーでないものは、別に数える
        ("tools/c/Cargo.toml", manifest("c", "left")),
        ("tools/c/Cargo.lock", cargo(&[("c", "left")])),
        (
            "pnpm-lock.yaml",
            pnpm(&[(".", "left"), ("web/app", "other")]),
        ),
        ("web/app/pnpm-lock.yaml", pnpm(&[(".", "other")])),
    ]);
    for (registry, name, score) in [
        (CRATES, "left", 10),
        (CRATES, "right", 1),
        (NPM, "left", 100),
        (NPM, "other", 7),
    ] {
        p.release(registry, name, score);
    }
    let out = p.dept("", &["--recursive"]);
    assert!(
        out.stderr.contains("crates/a/Cargo.lock は数えません"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("web/app/pnpm-lock.yaml は数えません"),
        "{}",
        out.stderr
    );
    let v = p.json("", &["--recursive"]);
    assert_eq!(
        paths(&v),
        ["Cargo.lock", "pnpm-lock.yaml", "tools/c/Cargo.lock"]
    );
    assert_eq!(totals(&v), [("js", 107), ("rust", 21)]);

    // 含む側を外したら、残ったほうを数える
    let v = p.json("", &["--recursive", "--exclude", "pnpm-lock.yaml"]);
    assert_eq!(totals(&v), [("js", 7), ("rust", 21)]);
}

#[test]
fn a_broken_lockfile_does_not_hide_the_others() {
    let p = tauri();
    p.write("broken/package-lock.json", "{");
    let md = p.out("r.md");
    let args = ["--recursive", "--report", &md];
    let out = p.dept("", &args);
    assert_eq!(out.code, 0);
    assert!(
        out.stderr.contains("warning: broken/package-lock.json: "),
        "{}",
        out.stderr
    );
    let v = p.json("", &args);
    assert_eq!(totals(&v), [("js", 78), ("rust", 133)]);
    assert_eq!(v["errors"], 1);
    assert_eq!(v["failed"][0]["path"], "broken/package-lock.json");
    assert!(p.read("r.md").contains("| `broken/package-lock.json` | "));

    // 読めないロックファイルと、調べられない依存を合わせて数える
    p.write("pnpm-lock.yaml", &pnpm(&[(".", "unknown")]));
    assert_eq!(p.json("", &["--recursive"])["errors"], 2);
}

#[test]
fn fails_when_nothing_can_be_scored() {
    let p = Project::new(&[
        ("a/package-lock.json", "{".into()),
        ("b/x.txt", String::new()),
    ]);
    let svg = p.out("b.svg");
    let out = p.dept("", &["--recursive", "--json", "--badge", &svg]);
    assert_eq!((out.code, out.stdout.as_str()), (1, ""));
    assert!(out.stderr.contains("a/package-lock.json"), "{}", out.stderr);
    assert!(!Path::new(&svg).exists());

    let out = p.dept("b", &["--recursive"]);
    assert_eq!(out.code, 1);
    for name in ["pnpm-lock.yaml", "package-lock.json", "Cargo.lock"] {
        assert!(out.stderr.contains(name), "{}", out.stderr);
    }
}

#[test]
fn fail_over_looks_at_each_toolchain() {
    let p = tauri();
    let code = |n| p.dept("", &["--recursive", "--fail-over", n]).code;
    assert_eq!(code("133"), 0, "合わせた 211 では見ない");
    assert_eq!(code("132"), 2);
}

#[test]
fn report_has_totals_then_each_lockfile() {
    let p = tauri();
    let md = p.out("r.md");
    p.dept("", &["--recursive", "--report", &md]);
    let md = p.read("r.md");
    let at = |s: &str| md.find(s).unwrap_or_else(|| panic!("{s}: {md}"));
    let order = [
        at("# dept: js 78, rust 133\n"),
        at("| js | **78** |"),
        at("| rust | **133** |"),
        at("## `pnpm-lock.yaml`(js)"),
        at("| 78 | `left` |"),
        at("## `src-tauri/Cargo.lock`(rust)"),
        at("| 133 | `right` |"),
    ];
    assert!(order.is_sorted(), "{md}");
}

#[test]
fn libyears_are_never_negative_zero() {
    let p = Project::new(&[("package-lock.json", npm("left"))]);
    p.release(NPM, "left", 0);

    for args in [&[][..], &["--recursive"]] {
        let md = p.out("report.md");
        let out = p.dept("", &[args, &["--report", &md]].concat());
        assert_eq!(out.code, 0, "{}", out.stderr);
        for text in [out.stdout, p.read("report.md")] {
            for line in text.lines().filter(|line| line.contains("libyears")) {
                assert!(!line.contains("-0"), "{line}");
            }
            assert!(text.contains("0.0 libyears"), "{text}");
        }
    }

    let single = p.json("", &[]);
    let all = p.json("", &["--recursive"]);
    for report in [&single, &all["lockfiles"][0], &all["toolchains"][0]] {
        assert_eq!(report["libyear"].to_string(), "0.0");
    }
}
