//! 配る実行ファイルに入る部品が、全部 `THIRD-PARTY-LICENSES.txt` に載っているかを確かめる。
//!
//! 一覧は `nix run .#update-licenses` が作る。ここでは、それとは別に `cargo tree` で数える。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// 配る target。release.yml とそろえる
const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

fn license_list() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("THIRD-PARTY-LICENSES.txt");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// 実行ファイルに入る部品の「名前 版」。dev・build・proc-macro だけの部品は入らない。
fn linked_crates() -> BTreeSet<String> {
    let mut crates = BTreeSet::new();
    for target in TARGETS {
        let output = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["tree", "--locked", "--target", target])
            .args(["--edges", "normal,no-proc-macro"])
            .args(["--prefix", "none", "--format", "{p}"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "cargo tree ({target}): {stderr}");
        // 1 行は「serde v1.0.229」。先頭の行は dept 自身
        for line in String::from_utf8(output.stdout).unwrap().lines().skip(1) {
            let mut words = line.split(' ');
            let name = words.next().unwrap();
            let version = words.next().unwrap().strip_prefix('v').unwrap();
            crates.insert(format!("{name} {version}"));
        }
    }
    assert!(crates.iter().any(|c| c.starts_with("serde ")), "{crates:?}");
    crates
}

/// 一覧の「名前 版」と、その本文
fn entries(list: &str) -> BTreeMap<&str, &str> {
    let start = format!("{}\nCrate: ", "=".repeat(80));
    let rule = format!("\n{}\n", "-".repeat(80));
    list.split(&start)
        .skip(1)
        .map(|entry| {
            let (header, text) = entry.split_once(&rule).unwrap_or((entry, ""));
            (header.lines().next().unwrap_or(""), text)
        })
        .collect()
}

/// 一覧に無いか、本文が空の部品があれば、その名前を挙げる
fn check(crates: &BTreeSet<String>, list: &str) -> Result<(), String> {
    let entries = entries(list);
    let missing: Vec<_> = crates
        .iter()
        .filter(|c| entries.get(c.as_str()).is_none_or(|t| t.trim().is_empty()))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "THIRD-PARTY-LICENSES.txt に無いか、本文が空の部品: {}(`nix run .#update-licenses` で作り直す)",
        missing.join(", ")
    ))
}

#[test]
fn every_linked_crate_is_in_the_license_list() {
    let list = license_list();
    if let Err(message) = check(&linked_crates(), &list) {
        panic!("{message}");
    }
    // 標準ライブラリは cargo tree に出ないので、項目があることだけを見る
    let entries = entries(&list);
    let std = entries
        .iter()
        .find(|(name, _)| name.starts_with("rust-std "));
    assert!(std.is_some_and(|(_, text)| !text.trim().is_empty()));
}

#[test]
fn a_missing_crate_fails_the_license_check() {
    let crates = linked_crates();
    let list = license_list();
    assert_eq!(check(&crates, &list), Ok(()));

    let removed = crates.iter().find(|c| c.starts_with("ureq ")).unwrap();
    let start = list.find(&format!("{}\nCrate: {removed}\n", "=".repeat(80)));
    let (before, entry) = list.split_at(start.unwrap());
    let rest = entry[1..].find(&"=".repeat(80)).map(|i| &entry[1 + i..]);
    // 見出しごと抜いたものと、見出しだけ残して本文を空にしたもの
    let header = entry.split_inclusive('\n').take(5).collect::<String>();
    for broken in [
        format!("{before}{}", rest.unwrap()),
        format!("{before}{header}\n{}", rest.unwrap()),
    ] {
        let message = check(&crates, &broken).unwrap_err();
        assert!(message.contains(removed.as_str()), "{message}");
        let others = crates.iter().filter(|c| *c != removed);
        for other in others {
            assert!(!message.contains(other.as_str()), "{message}");
        }
    }
}

/// 配る実行ファイルを作る Rust の版(release.yml)が、一覧に載せた標準ライブラリの版と同じか
#[test]
fn the_release_is_built_with_the_listed_rust() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release.yml");
    let Ok(workflow) = std::fs::read_to_string(&path) else {
        // nix のビルドの中には .github が無い。cargo test を直に動かす CI のほうで見る
        assert!(
            std::env::var_os("NIX_BUILD_TOP").is_some(),
            "{} が無い",
            path.display()
        );
        return;
    };
    let list = license_list();
    let entries = entries(&list);
    let listed = entries
        .keys()
        .find_map(|name| name.strip_prefix("rust-std "))
        .unwrap();
    let used: Vec<_> = workflow
        .lines()
        .filter_map(|line| line.trim().strip_prefix("toolchain: "))
        .map(|value| value.split(" #").next().unwrap().trim_matches('"'))
        .collect();
    assert_eq!(
        used, [listed; 2],
        "release.yml の toolchain と、一覧の rust-std の版が違う"
    );
}
