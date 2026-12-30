# dept

依存ライブラリが最新版からどれだけ遅れているかを、重み付きのスコアで表す CLI。
名前は dep(依存)と debt(負債)を重ねたもの。

アップデートの影響の大きさと優先順位を判断する指標として使う。
重みは恣意的でよく、数字が大きい依存から上げる、合計の推移を追う、といった使い方を想定している。

## 元ネタ

[gotanda.sre#1](https://gotanda-sre.connpass.com/event/402441/)(2026-09-18)での
寺井 省吾さん(株式会社YOUTRUST、[@krpk1900_dev](https://x.com/krpk1900_dev))の発表
「インフラ、バックエンド、フロントエンドのすべてを最新にする方法」で紹介された、
ライブラリアップグレードスコアの考え方を元にしている。既定の重み(major 30 / minor 3 / patch 1)もこの発表による。

## スコアの定義

現在のバージョンから最新の安定版までに実際に公開されたリリースを、直前のリリースとの差で
major / minor / patch に分類して数え、重みを掛けて足す。

```
score = major × 30 + minor × 3 + patch × 1   # 既定の重み
```

- 最新版はレジストリの既定バージョン(npm の `latest` タグ)。それが prerelease なら最大の安定版を使う。
  crates.io には既定のバージョンが無いので、yank されていない最大の安定版を使う。
- prerelease(`-beta` など)と、crates.io で yank された版は数えない。
- `0.x` の minor 上げは semver の慣習どおり破壊的変更とみなし、major として数える。
- 古い系列へのバックポート(`7.3.x` が `8.0.0` より後に出た場合など)も、semver の順序で間に入るものは数える。
- 参考として libyear(現在のバージョンと最新版の公開日の差、年単位)も表示する。

## 使い方

```bash
nix run github:shiroinock/dept -- path/to/project
```

Nix を使わない場合は、[リリース](https://github.com/shiroinock/dept/releases)からバイナリを取れる
(`aarch64-apple-darwin`、`x86_64-unknown-linux-gnu`、`aarch64-unknown-linux-gnu`)。
バイナリには GitHub Actions でビルドした来歴(SLSA build provenance)と SBOM(CycloneDX)の
attestation が付いているので、使う前に確かめられる。

```bash
gh release download -R shiroinock/dept -p 'dept-aarch64-apple-darwin.tar.gz'
gh attestation verify dept-aarch64-apple-darwin.tar.gz -R shiroinock/dept
tar -xzf dept-aarch64-apple-darwin.tar.gz dept
```

v0.4.1 からの tar.gz には、`dept`、`README.md`、`LICENSE` と、実行ファイルに入っている部品のライセンスの一覧
(`THIRD-PARTY-LICENSES.txt`)が入っている。

```
SCORE  PACKAGE     CURRENT  LATEST  MAJ  MIN  PAT  LIBYEAR  KIND
   68  react       18.3.1   19.3.1    1    3   29      2.5  prod
   10  zustand     5.0.9    5.1.0     0    1    7      0.9  prod

total: 78  (major 1 × 30 + minor 4 × 3 + patch 36 × 1)
2 / 3 packages outdated, 3.4 libyears
```

1 つのリポジトリにロックファイルが複数あるとき(Tauri のアプリの `pnpm-lock.yaml` と `src-tauri/Cargo.lock` など)は、
`--recursive` で全部見つけて、1 つずつ点数にする。`--recursive` と `--exclude` は、v0.4.0 から使える。

```bash
dept --recursive --exclude 'spikes/**' path/to/repo
```

```
== pnpm-lock.yaml ==
SCORE  PACKAGE         CURRENT  LATEST  MAJ  MIN  PAT  LIBYEAR  KIND
   43  react-arborist  4.1.2    5.3.4     1    3    4      0.1  prod
    1  vite            8.4.5    8.4.6     0    0    1      0.0  dev

total: 44  (major 1 × 30 + minor 3 × 3 + patch 5 × 1)
2 / 16 packages outdated, 0.1 libyears

== src-tauri/Cargo.lock ==
SCORE  PACKAGE                CURRENT  LATEST  MAJ  MIN  PAT  LIBYEAR  KIND
   30  notify-debouncer-full  0.7.0    0.8.0     1    0    0      0.8  prod
    3  async-trait            0.1.92   0.1.95    0    0    3      0.4  prod
    1  lru                    0.19.2   0.19.3    0    0    1      0.1  prod
    1  reqwest                0.13.5   0.13.6    0    0    1      0.3  prod
    1  tokio                  1.55.0   1.55.1    0    0    1      0.0  prod

total: 36  (major 1 × 30 + minor 0 × 3 + patch 6 × 1)
5 / 16 packages outdated, 1.6 libyears

js total: 44  (major 1 × 30 + minor 3 × 3 + patch 5 × 1), 2 / 16 packages outdated, 0.1 libyears
rust total: 36  (major 1 × 30 + minor 0 × 3 + patch 6 × 1), 5 / 16 packages outdated, 1.6 libyears
```

- 合計はツールチェーンごと(`pnpm-lock.yaml` と `package-lock.json` は js、`Cargo.lock` は rust)に出し、またいだ合計は出さない。
- git のリポジトリなら、git で管理しているファイルだけを見る。git が無いかリポジトリでなければディレクトリをたどり、
  `node_modules`・`target`・`.git` の中は見ない。シンボリックリンクはたどらず、git のサブモジュールの中も見ない。
- 上のロックファイルのワークスペースのメンバーに残っているロックファイルは、二重に数えないよう外し、警告を出す。
  `package-lock.json` はルートの依存しか数えないので、そのメンバーにあるロックファイルは外さず、別に数える。
- `--exclude` の glob は、渡したディレクトリからの相対パスに当てる。`*` は `/` をまたがず、`**` はまたぐ。
- 読めないロックファイルがあっても、ほかの結果は出す。全部読めないか、1 つも見つからなければ終了コード 1。
- `--json` は別の形になる。`mode` が `"recursive"` で(`--recursive` を付けないときは `mode` が無い)、
  `toolchains`(ツールチェーンごとの合計)、`lockfiles`(ロックファイルごとの結果。いつもの JSON に `path` と `toolchain` を足したもの)、
  `failed`(読めなかったロックファイル)、`errors`(調べられなかった依存と、読めなかったロックファイルの数)を持つ。

| オプション | 説明 |
| --- | --- |
| `[PATH]` | ロックファイルか、それを含むディレクトリ(既定は `.`) |
| `--recursive` | ディレクトリの下のロックファイルを全部見つけて、1 つずつ点数にする |
| `--exclude GLOB` | `--recursive` で外すロックファイル(何度でも書ける)。何にも当たらなければ警告を出す |
| `--weights 30,3,1` | 重み(MAJOR,MINOR,PATCH) |
| `--prod` | devDependencies(Cargo では dev-dependencies)を除く |
| `--json` | JSON で出力する(CI で保存して推移を見る用) |
| `--all` / `--top N` | 最新の依存も表示する / 表示件数を絞る |
| `--fail-over N` | 合計スコアが N を超えたら終了コード 2。`--recursive` では、どれか 1 つのツールチェーンの合計が超えたら |
| `--badge FILE` | README に貼るバッジ(SVG)を書く |
| `--report FILE` | どの依存がどれだけ遅れているかの Markdown のレポートを書く |
| `--badge-label dept` | バッジの左側の文字 |
| `--badge-colors 100,500` | バッジの色の境目(GREEN,YELLOW)。GREEN 以下は緑、YELLOW 以下は黄、それより上は赤 |
| `--concurrency 8` | レジストリへの同時リクエスト数 |
| `--cache-ttl 12` | キャッシュの有効期間(時間) |
| `--offline` / `--no-cache` | キャッシュだけを使う / キャッシュを使わない |

## README のバッジ

GitHub Actions で dept を定期的に走らせ、スコアのバッジを README に出せる。
バッジの SVG は dept が自分で作り、shields.io などの外部サービスは使わない。

| | |
| --- | --- |
| 1 つのロックファイルか、ツールチェーンが 1 つ | ![dept: 36](docs/badges/single.svg) |
| `--recursive` で、ツールチェーンが 2 つ | ![dept: js 44, rust 36](docs/badges/multi.svg) |
| 色は、区切りごとに `--badge-colors` の境目で付ける | ![dept: js 956, rust 6](docs/badges/colors.svg) |

```yaml
# .github/workflows/dept.yml
name: dept

on:
  push:
    branches: [main]
  schedule:
    - cron: "0 0 * * 1" # 毎週月曜
  workflow_dispatch:

permissions: {}

# 近い時刻に 2 つ走っても、古い結果があとから上書きしないようにする
concurrency:
  group: dept
  cancel-in-progress: true

jobs:
  dept:
    runs-on: ubuntu-latest
    permissions:
      contents: write # バッジのブランチに push する
    steps:
      - uses: actions/checkout@<sha> # v7
        with:
          persist-credentials: false
      - uses: shiroinock/dept@<sha> # v0.2.0
        # with:
        #   path: .              # ロックファイルか、それを含むディレクトリ
        #   recursive: true      # path の下のロックファイルを全部、ツールチェーンごとに点数にする
        #   exclude: spikes/**   # recursive で外すロックファイル(glob を空白で区切る)
        #   args: --prod         # dept に渡す追加の引数
        #   allow-errors: false  # 調べられなかった依存があっても置くか
        #   branch: dept-badge   # 置き先。空にすると push しない
```

バッジをクリックすると、どの依存がどれだけ遅れているかのレポート(`dept.md`)が開くようにする。

```markdown
[![dept](https://raw.githubusercontent.com/<owner>/<repo>/dept-badge/dept.svg)](https://github.com/<owner>/<repo>/blob/dept-badge/dept.md)
```

- アクションは、自分と同じバージョンの dept をリリースから取る。来歴の attestation を確かめてから使う。
  タグを付けたコミット(リリース)に固定して使う。
- 入力 `recursive` と `exclude` が使えるのは、v0.4.0 から。それより前のリリースのコミットを `uses` に書くと、
  その `action.yml` はこの 2 つの入力を知らないので、渡してもこれまでどおり 1 つのロックファイルだけを点数にする。
  次のリリースが要ると出して失敗するのは、この 2 つの入力に対応した `action.yml` に `recursive: true` か `exclude` を指定し、
  取ってきた dept が `--recursive` を知らないときだけ。
- `dept-badge` ブランチに `dept.svg`、`dept.md`、`dept.json` を置く。レポートはジョブのサマリーにも出す。ブランチは毎回 1 コミットに置き換え、中身が変わらなければ push しない。
- `raw.githubusercontent.com` を使うので、公開リポジトリ向け。
- 調べられなかった依存(レジストリのエラーなど)や、`recursive` で読めなかったロックファイルがあると、スコアが低く出るので、push せずに失敗にする。
  見つからない非公開パッケージなどがあって構わないなら `allow-errors: true` にする。
- `args` に `--fail-over N` を渡すと、バッジを置いたあとでジョブを失敗にする。
- 出力:`score`(合計スコア。`recursive` のときは空)、`scores`(`recursive` のときの、ツールチェーンごとの合計。`{"js":78,"rust":133}` のような JSON)、`dir`(`dept.svg`、`dept.md`、`dept.json` を置いたディレクトリ)。
- 対応するランナーは Linux(x64 / ARM64)と macOS(ARM64)。

## 対応状況

| ロックファイル | 対象 |
| --- | --- |
| `pnpm-lock.yaml`(lockfileVersion 6 / 9。pnpm 11 以降の、`---` で区切った複数の文書も読む) | 各 importer(ワークスペースの各パッケージ)の直接依存 |
| `package-lock.json`(lockfileVersion 2 / 3) | ルートパッケージの直接依存 |
| `Cargo.lock`(version 4 まで) | パッケージか、ワークスペースの各メンバーの直接依存 |

- ディレクトリを渡すと、上のロックファイルを探す。`pnpm-lock.yaml` と `package-lock.json` の両方があるときはファイルを指定する。そのどちらかの隣に `Cargo.lock` があるときは JS のほうを読み、`Cargo.lock` を読んでいないことを警告に出す。
  `--recursive` を付けると、並んでいるものも全部、別々に点数にする。
- ワークスペース内のパッケージ(`link:`)、`file:`・tarball・git から入れている依存は対象外。
- エイリアス(`npm:other@^1`)は実際のパッケージ名で調べる。
- モノレポで同じパッケージの同じバージョンが複数の importer にあれば 1 行にまとめる。

Cargo では:

- `Cargo.lock` だけでは直接の依存かどうかが分からないので、隣の `Cargo.toml` と各メンバーの `Cargo.toml` も読む。`cargo` コマンドは要らない。
- `optional = true` の依存と target ごとの依存(`[target.'cfg(…)'.dependencies]`)は、いまの環境で使うかどうかによらず数える。
- 同じ crate の複数の版が `Cargo.lock` にあれば、メンバーの指定に合う版を選ぶ。決められないときは、数えずに警告を出す。
- path(ワークスペースのメンバーを除く)・git・crates.io 以外のレジストリの依存は対象外で、警告を出す。
- 別名(`package = "…"`)は実際の crate 名で調べる。
- build-dependencies は種類を `build` として出し、`--prod` でも除かない。リリース用のビルドでも `build.rs` と一緒に使われ、
  成果物に影響するため。dev-dependencies は、テストや例にしか使われないので `--prod` で除く。

### バージョン情報の取り先

サードパーティの API は使わず、パッケージマネージャーが使うレジストリから直接取る。

- npm / pnpm:npm レジストリ(既定は `https://registry.npmjs.org/`)。
  `.npmrc` の `registry=` と `@scope:registry=` に従う(優先順は 環境変数 `npm_config_registry` > プロジェクトの `.npmrc` > `~/.npmrc`)。
  認証が要るレジストリにはまだ対応していない。
- Cargo:crates.io の [sparse index](https://doc.rust-lang.org/cargo/reference/registry-index.html)(`https://index.crates.io/`)。
  公開日も index の `pubtime` から取るので、crates.io の API は使わない。`pubtime` が無い版があれば、その依存の libyear は出さない。

HTTPS 通信では、OS に登録されたルート証明書を使ってサーバー証明書を検証する。
ルート証明書を 1 件も読み込めない場合は、組み込みの一覧(webpki-roots)を使う。

取った結果は、必要なフィールドだけを `$XDG_CACHE_HOME/dept/`(未設定なら `~/.cache/dept/`)にキャッシュする。
429 / 5xx と接続エラーは指数バックオフで再試行する。

## 開発

```bash
nix develop
cargo test
```

依存を変えたら(`Cargo.lock` が変わったら)、ライセンスの一覧も作り直してコミットする。忘れると `cargo test` が落ちる。

```bash
nix run .#update-licenses
```

許すライセンスは `scripts/third-party-licenses.py` の `ALLOWED` にあり、それ以外しか選べない部品があると、作り直すところで落ちる。
リリースに使う Rust の版は、`release.yml` の `toolchain` と `flake.nix` の `rustSrc` に、同じものを書く。上げるときは両方を変えて、
一覧を作り直す(違っていれば `cargo test` が落ちる)。

### リリース

1. `Cargo.toml` の `version` を上げる PR をマージする。
2. main の先頭に `v<version>` のタグを付けて push する。

   ```bash
   git tag v0.2.0 && git push origin v0.2.0
   ```

3. `release.yml` が、タグと `Cargo.toml` の version が同じかを確かめてから、各ターゲットをビルドする。
   tar.gz、`SHA256SUMS`、SBOM(`dept.cdx.json`)を下書きのリリースに載せ、来歴と SBOM の attestation を付ける。
4. job のまとめに出る下書きのページを開き、中身を見てから公開する。公開するまで、アクションは新しい版を取れない。

`v*` タグはルールセットで削除と付け替えを禁じ、リリースは immutable にしている(公開後にアセットを差し替えられない)。
