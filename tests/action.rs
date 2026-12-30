//! `action.yml` の「dept を走らせる」の中身を取り出して、bash で動かす。
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use yaml_rust2::YamlLoader;

/// `--recursive` を知らない、前の版の代わり
const OLD: &str = r#"#!/bin/sh
case "$*" in
  --version) echo "dept 0.3.1" ;;
  --help) echo "Usage: dept [OPTIONS] [PATH]" ;;
  *) echo "error: unexpected argument found" >&2; exit 2 ;;
esac
"#;

const NEEDS_RELEASE: &str = "次のリリースが要ります";

/// テストごとの一時ディレクトリ。終わったら消す
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dept-action-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// 終了コードと、標準出力・標準エラーを合わせたもの
    fn run(&self, dept: &Path, recursive: &str, exclude: &str) -> (i32, String) {
        let out = Command::new("bash")
            .args(["-c", &script()])
            .env("DEPT", dept)
            .env("RUNNER_TEMP", &self.0)
            .env("INPUT_PATH", &self.0)
            .env("INPUT_ARGS", "--offline")
            .env("RECURSIVE", recursive)
            .env("EXCLUDE", exclude)
            .env("ALLOW_ERRORS", "false")
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.code().unwrap(), String::from_utf8(text).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn script() -> String {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/action.yml")).unwrap();
    let yaml = &YamlLoader::load_from_str(&text).unwrap()[0];
    let step = yaml["runs"]["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|s| s["id"].as_str() == Some("run"))
        .unwrap();
    step["run"].as_str().unwrap().to_string()
}

#[test]
fn an_older_binary_fails_with_a_message_about_the_next_release() {
    let tmp = Temp::new("old");
    let old = tmp.0.join("old-dept");
    std::fs::write(&old, OLD).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (recursive, exclude) in [("true", ""), ("true", "spikes/**"), ("false", "spikes/**")] {
        let (code, text) = tmp.run(&old, recursive, exclude);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("::error::") && text.contains(NEEDS_RELEASE),
            "{text}"
        );
        assert!(text.contains("dept 0.3.1"), "{text}");
    }
    // どちらの入力も無ければ、前の版でも、これまでどおり dept を動かす
    let (_, text) = tmp.run(&old, "false", "");
    assert!(!text.contains(NEEDS_RELEASE), "{text}");
}

#[test]
fn the_current_binary_is_not_rejected() {
    let tmp = Temp::new("current");
    let dept = Path::new(env!("CARGO_BIN_EXE_dept"));
    // 空のディレクトリなので、dept まで届けば、ロックファイルが無いというエラーになる
    let (code, text) = tmp.run(dept, "true", "spikes/**");
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("対応するロックファイルがありません"),
        "{text}"
    );
    assert!(!text.contains(NEEDS_RELEASE), "{text}");
}
