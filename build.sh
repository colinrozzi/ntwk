#!/bin/sh
# Build ntwk: the node, the packages (ntwk-sync, ntwk-client), the actors composed of them (the
# default syncer), the cli app, then the ntwk binary that embeds them.
#
# Needs nix; Theater (../theater) beside this repo. The packr CLI (for composing) is installed into
# tools/packr on the first run. Output: build/*.wasm (the node, the packages, the composed actors:
# other apps link the packages from here) and cmd/target/release/ntwk
set -eu
cd "$(dirname "$0")"
wasm="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#lld -c"
host="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#libiconv nixpkgs#pkg-config nixpkgs#openssl -c"
compose="nix shell nixpkgs#binaryen -c env PATH=$PWD/tools/packr/bin:$PATH python3 tools/compose.py"
out=wasm32-unknown-unknown/release

[ -x tools/packr/bin/packr ] || $host cargo install -q packr --version 0.25.3 --root tools/packr

# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch node/src/lib.rs cli/src/lib.rs syncer/actor/src/lib.rs sync/package/src/lib.rs client/src/lib.rs
for d in node sync/package client syncer/actor cli; do
    (cd $d && $wasm cargo build -q --release --target wasm32-unknown-unknown)
done
mkdir -p build
cp node/target/$out/ntwk_node.wasm build/ntwk-node.wasm
cp sync/package/target/$out/ntwk_sync_package.wasm build/ntwk-sync.wasm
cp client/target/$out/ntwk_client.wasm build/ntwk-client.wasm
$compose -o build/ntwk-syncer.wasm syncer/actor/target/$out/ntwk_syncer_actor.wasm build/ntwk-sync.wasm build/ntwk-client.wasm
(cd cmd && $host cargo build -q --release)
echo "built build/*.wasm and cmd/target/release/ntwk"
