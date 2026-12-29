{
  description = "trst - Terminal UI client for Transmission";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6";
  };

  outputs =
    { nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);

      mkTrst =
        pkgs:
        let
          lib = pkgs.lib;
          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
              ./tests
              ./examples
            ];
          };
          linuxNativeBuildInputs = lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            pkgs.pkg-config
          ];
          linuxBuildInputs = lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            pkgs.dbus
          ];

          trst = pkgs.rustPlatform.buildRustPackage {
            pname = cargoToml.package.name;
            version = cargoToml.package.version;
            inherit src;

            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [ pkgs.makeBinaryWrapper ] ++ linuxNativeBuildInputs;
            buildInputs = linuxBuildInputs;

            # Tests run in checks.tests with --all-features to match CI without running twice.
            doCheck = false;

            postInstall = ''
              wrapProgram "$out/bin/trst" \
                --suffix PATH : ${lib.makeBinPath [ pkgs.openssh ]}
            '';

            meta = {
              description = "Terminal UI client for Transmission";
              homepage = "https://github.com/ervinpopescu/trst";
              license = lib.licenses.mit;
              mainProgram = "trst";
            };
          };

          mkCargoCheck =
            name: extraNativeBuildInputs: command:
            pkgs.stdenv.mkDerivation {
              name = "trst-${name}";
              inherit src;
              cargoDeps = trst.cargoDeps;

              nativeBuildInputs = [
                pkgs.cargo
                pkgs.rustc
                pkgs.rustPlatform.cargoSetupHook
              ]
              ++ extraNativeBuildInputs
              ++ linuxNativeBuildInputs;

              buildInputs = linuxBuildInputs;

              buildPhase = ''
                runHook preBuild
                export HOME="$(mktemp -d)"
                export PROPTEST_DISABLE_FORKING=1
                ${command}
                runHook postBuild
              '';

              installPhase = ''
                runHook preInstall
                touch "$out"
                runHook postInstall
              '';
            };
        in
        {
          inherit
            src
            trst
            linuxNativeBuildInputs
            linuxBuildInputs
            mkCargoCheck
            ;
        };
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          built = mkTrst pkgs;
        in
        {
          trst = built.trst;
          default = built.trst;
        }
      );

      devShells = forAllSystems (
        pkgs:
        let
          built = mkTrst pkgs;
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.cargo
              pkgs.rustc
              pkgs.clippy
              pkgs.rustfmt
              pkgs.cargo-llvm-cov
              pkgs.pre-commit
              pkgs.nixfmt
              pkgs.openssh
            ];
            nativeBuildInputs = built.linuxNativeBuildInputs;
            buildInputs = built.linuxBuildInputs;
          };
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);

      checks = forAllSystems (
        pkgs:
        let
          built = mkTrst pkgs;
        in
        {
          build = built.trst;
          tests = built.mkCargoCheck "tests" [ ] ''
            cargo test --all-features --offline --frozen
          '';
          clippy = built.mkCargoCheck "clippy" [ pkgs.clippy ] ''
            cargo clippy --all-features --offline --frozen -- -D warnings
          '';
          fmt =
            pkgs.runCommand "trst-fmt"
              {
                nativeBuildInputs = [
                  pkgs.cargo
                  pkgs.rustfmt
                  pkgs.nixfmt
                ];
              }
              ''
                cargo fmt --manifest-path ${built.src}/Cargo.toml -- --check
                nixfmt --check ${./flake.nix}
                touch "$out"
              '';
        }
      );
    };
}
