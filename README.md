# ntwk

A network of signed events, grouped into state machines, and the node that keeps them.

The core is small on purpose. A **node** is a store: it checks an event's signature and id, keeps
it, and tells its clients each time it stores one. Everything else is outside it:

- **apps** read the events and compute the state themselves;
- **syncers** move a state machine's events between nodes: a role an app plays with the sync
  library (`sync/`), or the default syncer (`syncer/`) for a node no app syncs.

An event's core is `author`, `sm` (the state machine it belongs to, named by its genesis's id) and
`parent`s; everything else is in its body. Order comes from ancestry alone, never arrival.

ntwk is the next shape of colinrozzi/field and field-node, which keep running the network meanwhile.
So far: the node, the sync library and default syncer, and `ntwk`, which runs a node and debugs it.

## Try it

```sh
./build.sh                      # needs nix, and Theater checked out at ../theater (see Building)
cmd/target/release/ntwk up      # in one terminal: runs the node and the cli app

ntwk new lobby                  # in another: start a chat
ntwk post lobby hello
ntwk follows lobby              # what it holds, then each new post as it lands
ntwk help
```

Only actors in the node's runtime can call it, so wherever apps run, a node runs beside them, and
nodes reach each other by syncing. `ntwk` is a node with a terminal attached: for
starting one, syncing it with others, and looking inside, not the way apps run. `ntwk up` hosts a
runtime (ntwk-host) with the node and the cli actor, which signs with a key the keys handler holds;
every other command hands its words to the cli actor through `up`'s socket. Everything lives in
`$NTWK_HOME`, or `~/.local/share/ntwk`.

Apps live in their own repos and bring their own node through ntwk-host: ntwk-chat is the first.

## Building

Nix is all it needs:

```sh
nix build github:colinrozzi/ntwk    # the wasms, in result/: no checkout needed
nix build                           # the same, from this checkout
nix develop                         # a shell with Rust (and wasm32), lld, binaryen, python3, packr
./build.sh                          # build/*.wasm and the ntwk binary; enters that shell by itself
```

`nix build` takes Theater from the flake's `theater` input, pinned in flake.lock. `build.sh` and cargo
take it from `../theater`, so they need it checked out there. To `nix build` with a local Theater:

```sh
nix build --override-input theater path:../theater
nix build --override-input theater "git+file:$(realpath ../theater)"    # only what git tracks
```

`path:` copies the whole folder into the store, `target/` and all: for a checkout you've built in,
use `git+file:`.

The two builds' wasms do the same but aren't the same bytes: cargo hashes the absolute path of a path
dependency into its symbols, which reorders functions. `nix build` compiles from store paths, so its
own output is the same each time.

## Packages

The parts an app reuses are packr packages: wasm with a typed (pact) surface that `tools/compose.py`
links into an actor, each keeping its own memory. An actor is an *entry* (which owns the actor's
exports, so Theater's callbacks: connections, messages) composed with the packages it's made of.
`./build.sh` puts them in `build/`:

- `ntwk-sync.wasm` (sync/package): the sync protocol. Exports `ntwk:sync/protocol`; imports
  `ntwk:sync/app`, which the actor gives it: its key, its node, its policy. No host imports.
- `ntwk-client.wasm` (client/): an app's client of its node: read events and watch notifications;
  write, sign and admit events; watch. Needs the rpc and keys handlers.
- `ntwk-syncer.wasm`: the default syncer, composed: `syncer/actor` + ntwk-sync + ntwk-client.

```sh
tools/compose.py -o my-actor.wasm my-entry.wasm build/ntwk-sync.wasm build/ntwk-client.wasm
```

Each import one package makes that another exports is linked (an import names a whole interface,
so declare all of an interface you import, as its package's .pact does); the rest stay host
imports. Needs `packr` 0.25 and binaryen's `wasm-merge`: both are in the dev shell.

### From another flake

`packages.<system>.default` is a folder of all of `build/*.wasm`; `ntwk-node`, `ntwk-sync`,
`ntwk-client` and `ntwk-syncer` are each a folder with just that one, and `packr` is the CLI that
composes them.

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  inputs.ntwk.url = "github:colinrozzi/ntwk";
  # inputs.ntwk.inputs.theater.follows = "theater";    # if you have a theater input too

  outputs = { nixpkgs, ntwk, ... }:
    let
      system = "aarch64-darwin";
      pkgs = nixpkgs.legacyPackages.${system};
      wasms = ntwk.packages.${system}.default;
    in {
      packages.${system}.default = pkgs.runCommand "my-actor"
        { nativeBuildInputs = [ ntwk.packages.${system}.packr pkgs.binaryen pkgs.python3 ]; } ''
        mkdir $out
        python3 ${ntwk}/tools/compose.py -o $out/my-actor.wasm \
          ${./my-entry.wasm} ${wasms}/ntwk-sync.wasm ${wasms}/ntwk-client.wasm
      '';
    };
}
```

## Syncing

Syncing is a role an app plays: the app knows what its state machines mean (which belong
together, who may have them, what to fetch now and what later), so it decides what to sync and
with whom. The protocol itself is a library, `sync/` (ntwk-sync): no I/O, bytes in and bytes out,
so the same crate runs in an actor and in plain tests. The app owns its connections and plugs in
its node and its policy (the `App` trait); the library does the handshake, reconciliation and push,
the same for every app, so any two nodes can sync what their apps both allow. What it syncs are
*scopes*: sets of events the app names, one state machine or a project and all its tickets,
reconciled as one set.

`syncer/` is the default syncer: the library in an actor of its own, each scope one state machine,
for a host that wants its node synced without an app doing it (`ntwk up` starts one). It
syncs per state machine: two syncers prove their keys to each other, each names the machines it
syncs and may serve to the other's key, and for each machine both named they reconcile (the sum
and count of its ids under a hex prefix, split 16 ways until a range holds 32 or fewer, then the
ids themselves) and push each new event from then on. Nothing of any other machine is offered,
fetched or accepted on that connection. See `sync/src/lib.rs`.

What a machine syncs with is up to its owner: `sync(sm, keys)` syncs it with my own nodes and those
keys' nodes. Keys are one folder per person (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`), so every
node of mine has the same node key, and `ntwk up` syncs everything with them (`everything`), taking
up any machine they have. Each lists its address in `$NTWK_PEERS` (`~/.local/share/ntwk/peers`) and
connects to every other one there: two `ntwk up`s in different homes find each other with no
setup. Someone else's node: `ntwk peer <host:port>`, and `ntwk sync <sm> <their node key>` on each
side (`ntwk sync` shows a node's key).

Not yet: unsubscribing a live connection; encryption; binding the handshake to the connection;
learning of a machine before syncing it (an invite).
