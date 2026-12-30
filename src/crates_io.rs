//! crates.io の sparse index から、crate のリリース一覧を取る。
//!
//! index は 1 行 1 版の JSON で、Cargo が依存を解決するときに読むものと同じ。
//! 形式:<https://doc.rust-lang.org/cargo/reference/registry-index.html>

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::fetch::{Fetcher, encode_path_segment};
use crate::registry::{Release, Releases};

const HOST: &str = "index.crates.io";

/// index の 1 行。使う欄だけを読む。
#[derive(Deserialize)]
struct Line {
    vers: String,
    #[serde(default)]
    yanked: bool,
    /// 公開日時。仕様では省略できるので、無ければ libyear を出さない
    pubtime: Option<String>,
}

pub fn releases(f: &Fetcher, name: &str) -> Result<Option<Releases>> {
    let lower = name.to_lowercase();
    f.cached(&["cargo", HOST, &lower], |f| {
        let Some(body) = f.get(&format!("https://{HOST}/{}", index_path(&lower)), &[])? else {
            return Ok(None);
        };
        parse(&body)
            .map(Some)
            .with_context(|| format!("{name} の index を解析できませんでした"))
    })
}

/// index の中のファイルの場所。名前の長さと先頭の 4 文字で分けてある(`se/rd/serde`)。
fn index_path(lower: &str) -> String {
    let file = encode_path_segment(lower);
    let chars: Vec<char> = lower.chars().collect();
    let part = |range: std::ops::Range<usize>| {
        encode_path_segment(&chars[range].iter().collect::<String>())
    };
    match chars.len() {
        n @ 0..=2 => format!("{n}/{file}"),
        3 => format!("3/{}/{file}", part(0..1)),
        _ => format!("{}/{}/{file}", part(0..2), part(2..4)),
    }
}

/// 既定の版(npm の `latest` タグにあたるもの)は無いので `default` は None。最大の安定版が目標になる。
pub fn parse(body: &str) -> Result<Releases> {
    let versions = body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let line: Line = serde_json::from_str(l)?;
            Ok(Release {
                version: line.vers,
                published: line.pubtime,
                yanked: line.yanked,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Releases {
        default: None,
        versions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_index_paths_by_name_length() {
        assert_eq!(index_path("a"), "1/a");
        assert_eq!(index_path("cc"), "2/cc");
        assert_eq!(index_path("syn"), "3/s/syn");
        assert_eq!(index_path("serde_json"), "se/rd/serde_json");
    }

    #[test]
    fn reads_lines_of_the_index() {
        let r = parse(
            r#"{"name":"x","vers":"0.1.0","deps":[],"cksum":"00","features":{},"yanked":true,"pubtime":"2024-01-01T00:00:00Z"}
{"name":"x","vers":"0.2.0-rc.1","deps":[],"cksum":"00","features":{},"yanked":false}
"#,
        )
        .unwrap();
        assert!(r.default.is_none());
        assert_eq!(r.versions.len(), 2);
        assert!(r.versions[0].yanked);
        assert_eq!(
            r.versions[0].published.as_deref(),
            Some("2024-01-01T00:00:00Z")
        );
        assert_eq!(r.versions[1].version, "0.2.0-rc.1");
        assert!(r.versions[1].published.is_none());
    }

    #[test]
    fn rejects_a_body_that_is_not_an_index() {
        assert!(parse("<html>blocked</html>").is_err());
    }
}
