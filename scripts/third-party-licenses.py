"""実行ファイルに入る部品のライセンスの一覧(THIRD-PARTY-LICENSES.txt)を作る。

`nix run .#update-licenses` から使う。ネットワークには出ない。

使い方: third-party-licenses.py <dept のルート> <rust-src を展開した所> <Unicode-3.0 の本文> <出すファイル>
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

# 配る target。release.yml とそろえる
TARGETS = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
]

# 許すライセンス。選べるときは、上にあるものを選ぶ。ここに無いものしか選べない部品があれば落ちる
ALLOWED = [
    "MIT",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "ISC",
    "BSD-3-Clause",
    "BSD-2-Clause",
    "Zlib",
    "Unicode-3.0",
    "CDLA-Permissive-2.0",
]

# 本文を、書いてある文で見分ける。どれにも当たらないファイルは、ただし書きとして必ず入れる
SIGNATURES = {
    "MIT": "Permission is hereby granted, free of charge, to any person obtaining a copy",
    "Apache-2.0": "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "Apache-2.0 WITH LLVM-exception": "LLVM Exceptions to the Apache 2.0 License",
    "ISC": "provided that the above copyright notice and this permission notice appear in all copies",
    "BSD-3-Clause": "Neither the name of",
    "Zlib": "This software is provided 'as-is', without any express or implied warranty",
    "Unicode-3.0": "UNICODE LICENSE V3",
    "CDLA-Permissive-2.0": "Community Data License Agreement - Permissive - Version 2.0",
    # 選ばないもの。見分けて、一覧から外すために要る
    "0BSD": "Permission to use, copy, modify, and/or distribute this software for any purpose "
    "with or without fee is hereby granted. THE SOFTWARE",
    "Unlicense": "This is free and unencumbered software released into the public domain",
}

LICENSE_FILE = re.compile(r"licen[sc]e|^copying|^copyright|^notice|^unlicense", re.I)
SOURCE_SUFFIXES = {".rs", ".c", ".h", ".inl", ".S", ".s", ".asm", ".pl"}
TEST_DIRS = {"tests", "test", "benches", "examples", "vendor", ".git", "target"}
COPYRIGHT = re.compile(r"^[^A-Za-z0-9\"']*(copyright\b.*)$", re.I)
COPYRIGHT_MARK = re.compile(r"\b(19|20)\d\d\b|\(c\)|©|ⓒ", re.I)

STD = "Rust standard library"
RULE = "=" * 80
THIN = "-" * 80


def squash(text):
    """空白の違いと、行の頭の // を無視して比べるための形。"""
    return " ".join(re.sub(r"^\s*//", "", text, flags=re.M).split())


def read(path):
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n").replace("\f", "")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n")


def choose(expression):
    """SPDX の式から、選ぶライセンスの集合を返す。許すものだけでは選べなければ None。"""
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))

    def either():
        options = [both()]
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            options.append(both())
        options = [o for o in options if o is not None]
        return min(options, key=lambda o: sorted(map(ALLOWED.index, o)), default=None)

    def both():
        parts = [one()]
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            parts.append(one())
        return None if None in parts else frozenset().union(*parts)

    def one():
        token = tokens.pop(0)
        if token == "(":
            inner = either()
            tokens.pop(0)
            return inner
        if tokens and tokens[0] == "WITH":
            tokens.pop(0)
            token += " WITH " + tokens.pop(0)
        return frozenset([token]) if token in ALLOWED else None

    chosen = either()
    if tokens:
        sys.exit(f"ライセンスの式を読めません: {expression}")
    return chosen


def walk(root):
    """root の下のファイルを、テストなどのディレクトリを除いて、いつも同じ順で返す。"""
    for directory, names, files in os.walk(root):
        names[:] = sorted(n for n in names if n not in TEST_DIRS)
        for name in sorted(files):
            yield Path(directory, name)


def copyright_lines(roots):
    """ソースの頭などに書いてある著作権表示の行を集める。"""
    found = set()
    for root in roots:
        for path in walk(root):
            if path.suffix not in SOURCE_SUFFIXES:
                continue
            for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
                match = COPYRIGHT.match(line)
                if match and COPYRIGHT_MARK.search(line):
                    text = re.sub(r"\s*See the COPYRIGHT$|\s*\*/$", "", match[1].strip())
                    found.add(squash(text))
    return sorted(found)


def section(name, version, declared, texts, roots, linked_by, authors=(), notices=()):
    chosen = choose(declared) if declared else None
    if chosen is None:
        sys.exit(f"{name} {version}: 許すライセンスを選べません({declared})")
    parts, seen, covered = [], set(), set()
    for label, text in texts:
        flat = squash(text)
        kinds = {k for k, signature in SIGNATURES.items() if signature in flat}
        if flat in seen or not flat or (kinds and not kinds & chosen):
            continue
        seen.add(flat)
        covered |= kinds
        parts.append(f"[{label}]\n\n{text}")
    if chosen - covered:
        sys.exit(f"{name} {version}: 本文が見つかりません({', '.join(sorted(chosen - covered))})")

    everything = " ".join(seen)
    lines = [*notices, *(c for c in copyright_lines(roots) if c not in everything)]
    if lines:
        parts.append("[Copyright notices in the source files]\n\n" + "\n".join(lines))
    if not lines and not COPYRIGHT_MARK.search(everything) and authors:
        names = [re.sub(r"\s*<[^>]*>", "", author) for author in authors]
        parts.append(
            "[No copyright line in the package; authors in its Cargo.toml]\n\n" + "\n".join(names)
        )

    licenses = " AND ".join(sorted(chosen, key=ALLOWED.index))
    header = [
        RULE,
        f"Crate: {name} {version}",
        f"License: {licenses} (declared: {declared})",
        f"Linked by: {', '.join(linked_by)}",
        THIN,
    ]
    return "\n".join(header) + "\n" + "\n\n".join(parts) + "\n"


def cargo(directory, *args):
    # --unit-graph と、標準ライブラリの Cargo.toml の書き方は、nightly だけのもの
    env = {**os.environ, "RUSTC_BOOTSTRAP": "1"}
    command = ["cargo", *args, "--locked", "--offline"]
    output = subprocess.run(command, cwd=directory, env=env, check=True, stdout=subprocess.PIPE)
    return json.loads(output.stdout)


def linked(directory, root_name, features=()):
    """root_name に入る部品。cargo がビルドするものの表(unit graph)を、ライブラリのつながりだけたどる。

    build.rs と proc-macro は、ビルドのときに動くだけなので、それにしか使われない部品は入らない。
    """
    metadata = cargo(directory, "metadata", "--format-version=1", *features)
    packages = {p["id"]: p for p in metadata["packages"]}
    found = {}
    for target in TARGETS:
        build = ["build", "--release", "--package", root_name, "--target", target]
        graph = cargo(directory, *build, *features, "-Zunstable-options", "--unit-graph")
        units = graph["units"]
        todo, seen = list(graph["roots"]), set()
        while todo:
            index = todo.pop()
            unit = units[index]
            if index in seen or {"custom-build", "proc-macro"} & set(unit["target"]["kind"]):
                continue
            seen.add(index)
            package = packages[unit["pkg_id"]]
            found[package["name"], package["version"]] = package
            todo += [dep["index"] for dep in unit["dependencies"]]
    return found


def crate_texts(root):
    return [(str(p.relative_to(root)), read(p)) for p in walk(root) if is_license(p)]


def is_license(path):
    return bool(LICENSE_FILE.search(path.name)) and path.suffix not in SOURCE_SUFFIXES


def std_sections(rust_src, unicode):
    """標準ライブラリのうち、rust のリポジトリの中にある分と、その依存。"""
    library = rust_src / "rust-src/lib/rustlib/src/rust/library"
    version = read(rust_src / "version").split()[0]
    features = ["--features", "std/panic-unwind,std/backtrace,std/compiler-builtins-c"]
    crates = linked(library, "std", features)
    in_tree = [p for p in crates.values() if p["source"] is None]
    builtins = next(p for p in in_tree if p["name"] == "compiler_builtins")

    # Cargo の依存としてではなく、#[path] で取り込まれているもの
    included = [library / d for d in ("backtrace", "stdarch/crates/core_arch", "portable-simd")]
    roots = [Path(p["manifest_path"]).parent for p in in_tree if p is not builtins] + included
    texts = [(name, read(rust_src / name)) for name in ("COPYRIGHT", "LICENSE-MIT", "LICENSE-APACHE")]
    for root in included:
        texts += [(f"{root.relative_to(library)}/{label}", text) for label, text in crate_texts(root)]
    texts.append(("core/src/unicode: Unicode-3.0", read(unicode)))
    # Unicode と University of Illinois の行は、Rust が配る COPYRIGHT-library.html にある表示
    sections = {
        ("rust-std", version): section(
            "rust-std",
            version,
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            texts,
            roots,
            [STD],
            notices=["Copyright 1991-2024 Unicode, Inc"],
        )
    }

    root = library / "compiler-builtins"
    texts = [(name, read(root / name)) for name in ("LICENSE.txt", "libm/LICENSE.txt")]
    sections["compiler_builtins", builtins["version"]] = section(
        "compiler_builtins",
        builtins["version"],
        builtins["license"],
        texts,
        [root / "compiler-builtins", root / "libm"],
        [STD],
        notices=["Copyright 2003-2019 University of Illinois at Urbana-Champaign"],
    )
    return sections, {k: p for k, p in crates.items() if p["source"] is not None}, version


def main():
    dept, rust_src, unicode, out = map(Path, sys.argv[1:])
    sections, std, version = std_sections(rust_src.resolve(), unicode)
    own = linked(dept, "dept")
    own = {k: p for k, p in own.items() if p["source"] is not None}
    for key in own.keys() | std.keys():
        package = own.get(key) or std[key]
        root = Path(package["manifest_path"]).parent
        linked_by = [n for n, crates in (("dept", own), (STD, std)) if key in crates]
        sections[key] = section(
            *key,
            package["license"],
            crate_texts(root),
            [root],
            linked_by,
            authors=package["authors"],
        )

    text = f"""THIRD-PARTY LICENSES

The dept executables contain the components listed below: Rust crates, and the
Rust standard library {version} with its own dependencies. dept itself is under
the MIT License (see LICENSE).

The list covers these targets; some components are in only some of them:
{chr(10).join('- ' + t for t in TARGETS)}

Generated by `nix run .#update-licenses`. Do not edit by hand.

"""
    text += "\n".join(sections[key] for key in sorted(sections))
    for path in ("/nix/store", "/home/", "/root/", "/build/", "/private/", "/Users/"):
        if path in text:
            sys.exit(f"作った場所のパスが入っています: {path}")
    out.write_text(text, encoding="utf-8")


main()
