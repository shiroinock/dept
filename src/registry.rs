//! レジストリから取ったリリースの一覧。エコシステムによらない形にそろえる。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Releases {
    /// バージョン指定なしで入るもの(npm の `latest` タグ)。無ければ None。
    pub default: Option<String>,
    pub versions: Vec<Release>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// RFC 3339 の公開日時。レジストリが返さなければ None。
    pub published: Option<String>,
    /// 取り下げられた(crates.io の yank)版か。リリースとしては数えないが、
    /// いま使っている版のことがあるので、公開日を引けるように一覧には残す。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yanked: bool,
}
