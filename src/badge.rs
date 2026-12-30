//! README に貼るバッジ(shields.io の flat と同じ見た目の SVG)を外部サービスなしで作る。

use anyhow::{Context, Result, bail};
use std::str::FromStr;

/// 色を変える境目。`green` 以下は緑、`yellow` 以下は黄、それより上は赤。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub green: u64,
    pub yellow: u64,
}

impl FromStr for Thresholds {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let parts: Vec<&str> = s.split(',').map(str::trim).collect();
        let [g, y] = parts.as_slice() else {
            bail!("GREEN,YELLOW の形で指定してください: {s}");
        };
        let num = |v: &str| {
            v.parse::<u64>()
                .with_context(|| format!("{v} は 0 以上の整数ではありません"))
        };
        let (green, yellow) = (num(g)?, num(y)?);
        if green > yellow {
            bail!("GREEN は YELLOW 以下にしてください: {s}");
        }
        Ok(Self { green, yellow })
    }
}

impl Thresholds {
    fn color(self, score: u64) -> &'static str {
        if score <= self.green {
            "#4c1"
        } else if score <= self.yellow {
            "#dfb317"
        } else {
            "#e05d44"
        }
    }
}

/// バッジの右側の 1 区切り。
pub struct Segment {
    /// 点数の前に出す名前。区切りが 1 つだけのときは出さない
    pub name: &'static str,
    pub score: u64,
}

/// `[ label | js 78 | rust 133 ]`。区切りが 1 つなら `[ label | 78 ]`。
pub fn render(label: &str, segments: &[Segment], thresholds: Thresholds) -> String {
    let values: Vec<String> = match segments {
        [one] => vec![one.score.to_string()],
        many => many
            .iter()
            .map(|s| format!("{} {}", s.name, s.score))
            .collect(),
    };
    // 文字の幅 + 左右 5px ずつの余白
    let lw = (text_width(label) + 10.0).round();
    let label = escape(label);
    let title = format!("{label}: {}", values.join(", "));

    let mut w = lw;
    let mut rects = String::new();
    let mut texts = text(lw / 2.0, &label);
    for (i, (value, segment)) in values.iter().zip(segments).enumerate() {
        let vw = (text_width(value) + 10.0).round();
        let color = thresholds.color(segment.score);
        rects += &format!(r#"<rect x="{w}" width="{vw}" height="20" fill="{color}"/>"#);
        if i > 0 {
            // 隣と同じ色でも境目が分かるように線を引く
            rects += &format!(r##"<path d="M{w} 0v20" stroke="#fff" stroke-opacity=".6"/>"##);
        }
        texts += &text(w + vw / 2.0, value);
        w += vw;
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="20" role="img" aria-label="{title}"><title>{title}</title><linearGradient id="s" x2="0" y2="100%"><stop offset="0" stop-color="#bbb" stop-opacity=".1"/><stop offset="1" stop-opacity=".1"/></linearGradient><clipPath id="r"><rect width="{w}" height="20" rx="3" fill="#fff"/></clipPath><g clip-path="url(#r)"><rect width="{lw}" height="20" fill="#555"/>{rects}<rect width="{w}" height="20" fill="url(#s)"/></g><g fill="#fff" text-anchor="middle" font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="11">{texts}</g></svg>
"##
    )
}

/// 影を付けた文字。`x` は中央の位置、`s` はエスケープ済みの文字。
fn text(x: f64, s: &str) -> String {
    format!(
        r##"<text x="{x}" y="15" fill="#010101" fill-opacity=".3">{s}</text><text x="{x}" y="14">{s}</text>"##
    )
}

/// Verdana 11px でのおおよその幅。フォントを読まずに済むよう、よく使う文字だけ表にしている。
fn text_width(s: &str) -> f64 {
    s.chars()
        .map(|c| match c {
            '0'..='9' => 7.0,
            'i' | 'l' | 'j' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' => 3.1,
            'f' | 't' | 'r' | 'I' | ' ' => 4.3,
            'm' | 'w' => 9.9,
            'M' | 'W' => 11.0,
            'A'..='Z' => 7.5,
            'a'..='z' => 6.6,
            '-' | '_' => 4.8,
            c if c.is_ascii() => 7.0,
            // 日本語などの全角
            _ => 11.0,
        })
        .sum()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Thresholds = Thresholds {
        green: 100,
        yellow: 500,
    };

    #[test]
    fn parses_thresholds() {
        assert_eq!("100, 500".parse::<Thresholds>().unwrap(), T);
        assert!("500,100".parse::<Thresholds>().is_err());
        assert!("100".parse::<Thresholds>().is_err());
    }

    #[test]
    fn picks_color() {
        assert_eq!(T.color(0), "#4c1");
        assert_eq!(T.color(100), "#4c1");
        assert_eq!(T.color(101), "#dfb317");
        assert_eq!(T.color(501), "#e05d44");
    }

    fn segment(name: &'static str, score: u64) -> Segment {
        Segment { name, score }
    }

    #[test]
    fn colors_each_segment() {
        let svg = render("dept", &[segment("js", 78), segment("rust", 133)], T);
        assert!(
            svg.contains("<title>dept: js 78, rust 133</title>"),
            "{svg}"
        );
        assert!(svg.contains(">js 78</text>"), "{svg}");
        assert!(svg.contains(">rust 133</text>"), "{svg}");
        // js は緑、rust は黄
        let (green, yellow) = (svg.find("#4c1").unwrap(), svg.find("#dfb317").unwrap());
        assert!(green < yellow, "{svg}");
        assert_eq!(svg.matches(r##"height="20" fill="#"##).count(), 3, "{svg}");
    }

    /// 区切りが 1 つのバッジは、ツールチェーンごとに区切る前の版と同じ文字列
    #[test]
    fn a_single_segment_has_no_name() {
        let svg = render("dept", &[segment("js", 78)], T);
        assert_eq!(
            svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="58" height="20" role="img" aria-label="dept: 78"><title>dept: 78</title><linearGradient id="s" x2="0" y2="100%"><stop offset="0" stop-color="#bbb" stop-opacity=".1"/><stop offset="1" stop-opacity=".1"/></linearGradient><clipPath id="r"><rect width="58" height="20" rx="3" fill="#fff"/></clipPath><g clip-path="url(#r)"><rect width="34" height="20" fill="#555"/><rect x="34" width="24" height="20" fill="#4c1"/><rect width="58" height="20" fill="url(#s)"/></g><g fill="#fff" text-anchor="middle" font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="11"><text x="17" y="15" fill="#010101" fill-opacity=".3">dept</text><text x="17" y="14">dept</text><text x="46" y="15" fill="#010101" fill-opacity=".3">78</text><text x="46" y="14">78</text></g></svg>
"##
        );
    }

    #[test]
    fn renders_svg() {
        let svg = render("a&b", &[segment("js", 1485)], T);
        assert!(svg.starts_with("<svg "), "{svg}");
        assert!(svg.contains(r#"aria-label="a&amp;b: 1485""#), "{svg}");
        assert!(svg.contains("#e05d44"), "{svg}");
        assert!(!svg.contains("a&b"), "{svg}");
    }
}
