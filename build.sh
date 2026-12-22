#!/bin/sh
# Build the node and the cli app to wasm, then the ntwk binary that embeds them.
# Needs nix; Theater (../theater) beside this repo. Output: cmd/target/release/ntwk
set -eu
cd "$(dirname "$0")"
wasm="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#lld -c"
host="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#libiconv nixpkgs#pkg-config nixpkgs#openssl -c"
# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch node/src/lib.rs cli/src/lib.rs syncer/actor/src/lib.rs
(cd node && $wasm cargo build -q --release --target wasm32-unknown-unknown)
(cd cli && $wasm cargo build -q --release --target wasm32-unknown-unknown)
(cd syncer/actor && $wasm cargo build -q --release --target wasm32-unknown-unknown)
(cd cmd && $host cargo build -q --release)
echo "built cmd/target/release/ntwk"
