#!/bin/sh
# Build ntwk: the node, the packages (ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client, and the
# libraries ntwk-accepting and ntwk-quorum), the actors composed of them (the
# default syncer), the cli app, then the ntwk binary that embeds them.
#
# Needs nix. Runs in the flake's dev shell (nix develop), and enters it by itself when started
# outside. Output: build/*.wasm (the node, the packages, the composed actors) and
# cmd/target/release/ntwk
set -eu
cd "$(dirname "$0")"
[ -n "${NTWK_DEV_SHELL:-}" ] || exec nix develop "$PWD" -c ./build.sh
unset NTWK_WASMS # embed the wasms built here, even from an app's dev shell
out=wasm32-unknown-unknown/release

# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch node/src/lib.rs cli/src/lib.rs syncer/actor/src/lib.rs sync/package/src/lib.rs peers/src/lib.rs causal/package/src/lib.rs client/src/lib.rs \
    accepting/package/src/lib.rs quorum/package/src/lib.rs quorum/tests/runtime/actor/src/lib.rs
for d in node sync/package peers causal/package client accepting/package quorum/package quorum/tests/runtime/actor syncer/actor cli; do
    (cd $d && cargo build -q --release --target wasm32-unknown-unknown)
done
mkdir -p build
cp node/target/$out/ntwk_node.wasm build/ntwk-node.wasm
cp sync/package/target/$out/ntwk_sync_package.wasm build/ntwk-sync.wasm
cp peers/target/$out/ntwk_peers.wasm build/ntwk-peers.wasm
cp causal/package/target/$out/ntwk_causal_package.wasm build/ntwk-causal.wasm
packr inspect build/ntwk-causal.wasm >/dev/null # its interface can be found
cp client/target/$out/ntwk_client.wasm build/ntwk-client.wasm
cp accepting/package/target/$out/ntwk_accepting_package.wasm build/ntwk-accepting.wasm
cp quorum/package/target/$out/ntwk_quorum_package.wasm build/ntwk-quorum.wasm
# for quorum/tests/runtime's tests
python3 tools/compose.py -o quorum/tests/runtime/actor/target/app.wasm quorum/tests/runtime/actor/target/$out/ntwk_quorum_test_actor.wasm build/ntwk-client.wasm build/ntwk-accepting.wasm build/ntwk-quorum.wasm
python3 tools/compose.py -o build/ntwk-syncer.wasm syncer/actor/target/$out/ntwk_syncer_actor.wasm build/ntwk-sync.wasm build/ntwk-peers.wasm build/ntwk-client.wasm
(cd cmd && cargo build -q --release)
echo "built build/*.wasm and cmd/target/release/ntwk"
