{
  description = "dept: 依存ライブラリの遅れを major/minor/patch の重み付きでスコア化する";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    flake-utils.lib.eachSystem [ "aarch64-darwin" "x86_64-linux" "aarch64-linux" ] (
      system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        dept = pkgs.rustPlatform.buildRustPackage {
          pname = cargoToml.package.name;
          version = cargoToml.package.version;
          src = pkgs.lib.cleanSource ./.;
          cargoLock.lockFile = ./Cargo.lock;
          # テストで git のリポジトリを作る
          nativeCheckInputs = [ pkgs.gitMinimal ];
          meta = {
            description = "Score how far your dependencies lag behind their latest releases";
            mainProgram = "dept";
          };
        };
        # 標準ライブラリのソース。release.yml の stable とそろえる(配る実行ファイルは、nixpkgs の rustc では作らない)
        rustSrc = pkgs.fetchzip {
          url = "https://static.rust-lang.org/dist/rust-src-1.100.1.tar.xz";
          hash = "sha256-QsQsiehEIUshhl6o2idXnFY9jFHmu10JUx6zPEZM4CM=";
        };
        # 実行ファイルに入る部品のライセンスの一覧
        thirdPartyLicenses = pkgs.stdenvNoCC.mkDerivation {
          name = "THIRD-PARTY-LICENSES.txt";
          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.lock
              ./Cargo.toml
              ./src
            ];
          };
          cargoDeps = pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
          nativeBuildInputs = [
            pkgs.cargo
            pkgs.python3
            pkgs.rustPlatform.cargoSetupHook
            pkgs.rustc
          ];
          buildPhase = ''
            python3 ${./scripts/third-party-licenses.py} . ${rustSrc} \
              ${pkgs.spdx-license-list-data.text}/text/Unicode-3.0.txt "$out"
          '';
          dontInstall = true;
          dontFixup = true;
        };
        updateLicenses = pkgs.writeShellScriptBin "update-licenses" ''
          set -euo pipefail
          if [ ! -f Cargo.lock ]; then
            echo "リポジトリのルートで動かしてください" >&2
            exit 1
          fi
          cat ${thirdPartyLicenses} > THIRD-PARTY-LICENSES.txt
        '';
      in
      {
        packages.default = dept;
        apps.default = flake-utils.lib.mkApp { drv = dept; };
        apps.update-licenses = flake-utils.lib.mkApp { drv = updateLicenses; };
        checks.default = dept;
        # コミットした一覧が、いま作り直したものと同じか
        checks.licenses = pkgs.runCommand "check-licenses" { } ''
          diff -u ${./THIRD-PARTY-LICENSES.txt} ${thirdPartyLicenses}
          touch "$out"
        '';
        devShells.default = pkgs.mkShell {
          inputsFrom = [ dept ];
          packages = with pkgs; [
            clippy
            rustfmt
            rust-analyzer
          ];
        };
        formatter = pkgs.nixfmt;
      }
    );
}
