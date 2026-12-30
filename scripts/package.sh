#!/usr/bin/env bash
# 配る tar.gz を作る。中身は dept・README.md・LICENSE・THIRD-PARTY-LICENSES.txt の4つ。
# 使い方: scripts/package.sh <target> <実行ファイル> <出す所>
set -euo pipefail

if [ $# -ne 3 ]; then
  echo "使い方: $0 <target> <実行ファイル> <出す所>" >&2
  exit 2
fi
target=$1
binary=$2
out=$3
root=$(cd "$(dirname "$0")/.." && pwd)

for file in "$binary" "$root/README.md" "$root/LICENSE" "$root/THIRD-PARTY-LICENSES.txt"; do
  if [ ! -f "$file" ] || [ ! -s "$file" ]; then
    echo "無いか、空です: $file" >&2
    exit 1
  fi
done

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
cp "$binary" "$staging/dept"
chmod 755 "$staging/dept"
cp "$root/README.md" "$root/LICENSE" "$root/THIRD-PARTY-LICENSES.txt" "$staging/"

mkdir -p "$out"
# macOS の tar が、拡張属性を ._* というファイルにして足さないようにする
COPYFILE_DISABLE=1 tar -czf "$out/dept-$target.tar.gz" -C "$staging" \
  dept README.md LICENSE THIRD-PARTY-LICENSES.txt
