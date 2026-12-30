{
  description = "ntwk: a network of signed events, and the node that keeps them";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        inherit (pkgs) lib;

        # Composes packages into actors (tools/compose.py). Its crate carries its Cargo.lock
        packr = pkgs.rustPlatform.buildRustPackage rec {
          pname = "packr";
          version = "0.26.0";
          src = pkgs.fetchCrate {
            inherit pname version;
            hash = "sha256-16WlOSTok72HdbxUDfIULfbx5geXreNT8wAmLUhNC60=";
          };
          cargoHash = "sha256-+QevLUxYv/ot4KMHNsAUQ8zyPh7UkFrm4tc338NDafg=";
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.zstd ];
          # its tests want wasm fixtures built outside the crate
          doCheck = false;
          meta.mainProgram = "packr";
        };

        # tools/compose.py, with what it runs
        ntwk-compose = pkgs.writeShellApplication {
          name = "ntwk-compose";
          runtimeInputs = [ packr pkgs.binaryen pkgs.python3 ];
          text = "exec python3 ${./tools/compose.py} \"$@\"";
        };

        # One wasm crate, built as build.sh does. `dir` is the crate, `files` the part of this repo
        # it needs. Theater comes by git, at the revision in the crate's Cargo.lock
        wasm = { name, dir, files ? dir, lib-name }: pkgs.stdenv.mkDerivation (final: {
          inherit name;
          src = lib.fileset.toSource { root = ./.; fileset = files; };
          crate = lib.removePrefix "${toString ./.}/" (toString dir);
          sourceRoot = "source/${final.crate}";
          cargoDeps = pkgs.rustPlatform.importCargoLock {
            lockFile = dir + "/Cargo.lock";
            allowBuiltinFetchGit = true;
          };
          nativeBuildInputs = with pkgs; [ cargo rustc lld rustPlatform.cargoSetupHook ];
          # Built from the store, not from the unpacked copy: cargo hashes a path dependency's
          # absolute path into its symbols, and the build folder's differs from build to build
          buildPhase = ''
            runHook preBuild
            cargo build --release --offline --locked --target wasm32-unknown-unknown \
              --manifest-path $src/$crate/Cargo.toml --target-dir target
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            install -Dm644 target/wasm32-unknown-unknown/release/${lib-name}.wasm $out/${name}.wasm
            runHook postInstall
          '';
          # the wasm as cargo made it
          dontFixup = true;
        });

        # the crate all of them read and write events with
        event = lib.fileset.unions [ ./event/Cargo.toml ./event/src ];
        accepting = lib.fileset.unions [ ./accepting/Cargo.toml ./accepting/src ];

        ntwk-node = wasm {
          name = "ntwk-node";
          dir = ./node;
          # not its docs and tests
          files = lib.fileset.union event (lib.fileset.difference ./node (lib.fileset.unions [ ./node/README.md ./node/tests ]));
          lib-name = "ntwk_node";
        };
        ntwk-dialer = wasm {
          name = "ntwk-dialer";
          dir = ./dialer;
          lib-name = "ntwk_dialer";
        };
        ntwk-sync = wasm {
          name = "ntwk-sync";
          dir = ./sync/package;
          files = lib.fileset.union event ./sync;
          lib-name = "ntwk_sync_package";
        };
        ntwk-causal = wasm {
          name = "ntwk-causal";
          dir = ./causal/package;
          # the library and the package, not their tests
          files = lib.fileset.difference ./causal ./causal/tests;
          lib-name = "ntwk_causal_package";
        };
        ntwk-client = wasm {
          name = "ntwk-client";
          dir = ./client;
          files = lib.fileset.union event ./client;
          lib-name = "ntwk_client";
        };
        # libraries: what an app may use, and needn't, to interoperate
        ntwk-accepting = wasm {
          name = "ntwk-accepting";
          dir = ./accepting/package;
          files = lib.fileset.unions [ event accepting ./accepting/package ];
          lib-name = "ntwk_accepting_package";
        };
        ntwk-quorum = wasm {
          name = "ntwk-quorum";
          dir = ./quorum/package;
          files = lib.fileset.unions [ event accepting ./quorum/Cargo.toml ./quorum/src ./quorum/package ];
          lib-name = "ntwk_quorum_package";
        };
        # the default syncer's entry, before composing: its name is the crate's, as compose.py puts
        # component names in the actor
        syncer-entry = wasm {
          name = "ntwk_syncer_actor";
          dir = ./syncer/actor;
          files = lib.fileset.unions [ event ./syncer/actor ./dialer/manifest.toml ];
          lib-name = "ntwk_syncer_actor";
        };
        ntwk-syncer = pkgs.runCommand "ntwk-syncer" { nativeBuildInputs = [ ntwk-compose ]; } ''
          mkdir $out
          ntwk-compose -o $out/ntwk-syncer.wasm \
            ${syncer-entry}/ntwk_syncer_actor.wasm \
            ${ntwk-sync}/ntwk-sync.wasm ${ntwk-client}/ntwk-client.wasm
        '';
      in
      {
        packages = {
          inherit packr ntwk-compose ntwk-node ntwk-dialer ntwk-sync ntwk-causal ntwk-client ntwk-accepting ntwk-quorum ntwk-syncer;

          # all of build/*.wasm in one folder
          default = pkgs.runCommand "ntwk" { } ''
            mkdir $out
            cp ${ntwk-node}/*.wasm ${ntwk-dialer}/*.wasm ${ntwk-sync}/*.wasm ${ntwk-causal}/*.wasm ${ntwk-client}/*.wasm ${ntwk-accepting}/*.wasm ${ntwk-quorum}/*.wasm ${ntwk-syncer}/*.wasm $out
          '';
        };

        # What build.sh needs, and the tests
        devShells.default = pkgs.mkShell {
          packages = [ packr ] ++ (with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            lld
            binaryen
            python3
            pkg-config
          ]);
          buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
          NTWK_DEV_SHELL = "1";
        };
      });
}
