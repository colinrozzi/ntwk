# ntwk

Networks of signed events, called ntwks, and the node that keeps them.

**[PRINCIPLES.md](PRINCIPLES.md)** holds the decisions that shape this project, with the reason for each. Read it before changing how things work.

The core is small on purpose. A **node** is a store: it checks what an event alone shows (its
encoding, id and signature), keeps it, and tells its clients each time it stores one. Everything else is outside it:

- **apps** read the events and compute the state themselves;
- **syncers** move a ntwk's events between nodes: a role an app plays with the sync
  library (`sync/`), or the default syncer (`syncer/`) for a node no app syncs.

An event's core is its `ntwk` (named by its genesis's id), its `author` and its `parent`s; everything
else is in its body. Order comes from ancestry alone, never arrival. The format, and why it's that
way, is in [docs/EVENTS.md](docs/EVENTS.md); `event/` reads and writes it. The node
doesn't wait for an event's parents, so a reader has to be ready for ones it doesn't hold: `causal/`
hands an app events only once their parents have been delivered.

Outside the node, the code still says "state machine" (`sm`) for a ntwk.

What a state machine accepts of a ntwk is a ntwk too, derived from it: `accepting/` writes those, and
`quorum/` the ones that need consensus.

ntwk grew out of colinrozzi/field and field-node.

## Try it

```sh
./build.sh                      # needs nix, nothing else (see Building)
cmd/target/release/ntwk up      # in one terminal: runs the node and the cli app

ntwk new lobby                  # in another: start a chat
ntwk post lobby hello
ntwk follows lobby              # what it holds, then each new post as it lands
ntwk help
```

Only actors in the node's runtime can call it, so wherever apps run, a node runs beside them, and
nodes reach each other by syncing. `ntwk` is a node with a terminal attached: for
starting one, syncing it with others, and looking inside, not the way apps run. `ntwk up` hosts a
runtime (ntwk-host) with the node and the cli actor, which signs with your key, held by the keys handler;
every other command hands its words to the cli actor through `up`'s socket. Everything lives in
`$NTWK_HOME`, or `~/.local/share/ntwk`.

Apps live in their own repos and bring their own node through ntwk-host: ntwk-tickets, ntwk-agents,
ntwk-chat and pack-registry.

## Building

Nix is all it needs:

```sh
nix build github:colinrozzi/ntwk    # the wasms, in result/: no checkout needed
nix build                           # the same, from this checkout
nix develop                         # a shell with Rust (and wasm32), lld, binaryen, python3, packr
./build.sh                          # build/*.wasm and the ntwk binary; enters that shell by itself
```

Theater's crates are git dependencies, all of them `git = "https://github.com/colinrozzi/theater",
branch = "main"`, at the revision each crate's Cargo.lock pins; `nix build` fetches the same ones.
Spell it the same way in any crate that uses ntwk's: to cargo, a different `branch` or `rev` is a
different Theater, with types that don't match. `tools/update-deps.sh` takes the newest main in all
of them.

The two builds' wasms do the same but aren't the same bytes: cargo hashes the absolute path of a path
dependency into its symbols, which reorders functions. `nix build` compiles from store paths, so its
own output is the same each time.

Tests that run on a Theater runtime are a crate of their own, in `<lib>/tests/runtime/`, so a library's
other tests build without Theater. They need `./build.sh` first.

### With a local Theater

To change Theater and ntwk together, with Theater checked out at `../theater`:

```sh
tools/local-deps.sh on          # cargo takes Theater's crates from ../theater
./build.sh
tools/local-deps.sh off         # back to the pinned ones
```

It writes a gitignored `.cargo/config.toml` with cargo's `[patch]`. While it's on, cargo rewrites the
Cargo.locks without Theater's revision: don't commit them (`off` puts the committed ones back), and
use `./build.sh`, not `nix build`, which can't see `../theater`. Cargo warns of patches a crate has
no use for; that's fine.

## Packs

The parts an app reuses are packs, which packr builds: wasm with a typed (pact) surface that `tools/compose.py`
links into an actor, each keeping its own memory. An actor is an *entry* (which owns the actor's
exports, so Theater's callbacks: connections, messages) composed with the packs it's made of.
`./build.sh` puts them in `build/`:

- `ntwk-sync.wasm` (sync/package): the sync protocol. Exports `ntwk:sync/protocol`; imports
  `ntwk:sync/app`, which the actor gives it: its key, its node, its policy, and randomness. No host imports.
- `ntwk-causal.wasm` (causal/package): causal delivery. An app gives it a ntwk's events as they come,
  and gets each back once all its parents in that ntwk have been, in an order every node agrees on
  (by depth, then id). It knows the heads, and what waits for which missing parents. Exports
  `ntwk:causal/delivery`; imports nothing. `causal/` is the same as a crate, for a pack that would
  rather have it inside: see `causal/src/lib.rs`, also for parents in other ntwks.
- `ntwk-peers.wasm` (peers/): the connections of an actor that syncs: it connects to peers and stays connected, takes
  connections in, and sends and drops as ntwk-sync says. The entry hands it Theater's tcp calls. Needs the tcp handler.
- `ntwk-client.wasm` (client/): an app's client of its node: read events, and what a watch notification tells of;
  write, sign and admit events; watch; and how far the node's log goes. Needs the rpc and keys handlers.
- `ntwk-syncer.wasm`: the default syncer, composed: `syncer/actor` + ntwk-sync + ntwk-peers + ntwk-client.

And libraries beside the core, for apps that want them. Each is a crate that does no I/O, and in `package/` a pack
that works through ntwk-client, so an actor has that one too:

- `ntwk-accepting.wasm` (accepting/): writes what a state machine accepts, as a ntwk
  ([accepting/README.md](accepting/README.md)). Exports `ntwk:accepting/output`; no host imports.
- `ntwk-quorum.wasm` (quorum/): what enough member nodes accepted is final
  ([docs/proposals/QUORUM.md](docs/proposals/QUORUM.md)). Exports `ntwk:quorum/rule`; no host imports.

```sh
tools/compose.py -o my-actor.wasm my-entry.wasm build/ntwk-sync.wasm build/ntwk-peers.wasm build/ntwk-client.wasm
```

Each import one pack makes that another exports is linked (an import names a whole interface,
so declare all of an interface you import, as its pack's .pact does); the rest stay host
imports. Needs `packr` 0.26 and binaryen's `wasm-merge`: both are in the dev shell, and
`nix run github:colinrozzi/ntwk#ntwk-compose -- -o ...` brings its own.

### From another flake

`packages.<system>.default` is a folder of all of `build/*.wasm`; `ntwk-node`, `ntwk-sync`, `ntwk-peers`, `ntwk-causal`,
`ntwk-client`, `ntwk-accepting`, `ntwk-quorum` and `ntwk-syncer` are each a folder with just that one, `ntwk-compose` is
`tools/compose.py` as a command with all it needs, and `packr` is the CLI it uses.

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  inputs.ntwk.url = "github:colinrozzi/ntwk";

  outputs = { nixpkgs, ntwk, ... }:
    let
      system = "aarch64-darwin";
      pkgs = nixpkgs.legacyPackages.${system};
      wasms = ntwk.packages.${system}.default;
    in {
      packages.${system}.default = pkgs.runCommand "my-actor"
        { nativeBuildInputs = [ ntwk.packages.${system}.ntwk-compose ]; } ''
        mkdir $out
        ntwk-compose -o $out/my-actor.wasm \
          ${./my-entry.wasm} ${wasms}/ntwk-sync.wasm ${wasms}/ntwk-peers.wasm ${wasms}/ntwk-client.wasm
      '';
    };
}
```

### The host crates, from another repo

An app's own host takes `ntwk-host` and `ntwk-syncer` from git. They embed the node's and the syncer's
wasms, which git doesn't have, so building them needs `NTWK_WASMS` set to a folder with those: the
flake's default package, at the same revision. An app's dev shell can set it:

```nix
NTWK_WASMS = "${ntwk.packages.${system}.default}";
```

In this checkout, without it, they take the wasms from `build/`. ntwk-agents and ntwk-chat do all this,
and check that Cargo.lock and flake.lock pin the same ntwk.

## Syncing

Syncing is a role an app plays: the app knows what its ntwks mean (which belong
together, who may have them, what to fetch now and what later), so it decides what to sync and
with whom. The protocol itself is a library, `sync/` (ntwk-sync): no I/O, bytes in and bytes out,
so the same crate runs in an actor and in plain tests. The app owns its connections and plugs in
its node and its policy (the `App` trait); the library does the handshake, reconciliation and push,
the same for every app, so any two nodes can sync what their apps both allow. What it syncs are
*scopes*: sets of events the app names, one ntwk or several, reconciled as one set. Peers sync a
scope when both name it the same, so a ntwk's scope is its id's 64 hex, without the `sha256:`, in
every app.

`syncer/` is the default syncer: the library in an actor of its own, each scope one ntwk,
for a host that wants its node synced without an app doing it (`ntwk up` starts one). It
syncs per ntwk: two syncers prove their keys to each other, each names the ntwks it
syncs and may serve to the other's key, and for each ntwk both named they reconcile (the sum
and count of its ids under a hex prefix, split 16 ways until a range holds 32 or fewer, then the
ids themselves) and push each new event from then on. Nothing of any other ntwk is offered,
fetched or accepted on that connection. See `sync/src/lib.rs`.

Any number of one person's nodes, or anyone's, can sync with a node at once: a connection is told apart by
itself, never by whose it is. Each side says how much it takes before it has dealt with it, and is sent no
more, so one that's slow, or stops reading, holds up only itself. An app that drives its connections from one
actor also bounds its sends (Theater's `set-write-timeout`), for a peer too old to say what it takes, and
closes a connection a send failed on.

Nor does it wait to be connected: it uses Theater's `connect-async`, and hears of the connection, or the error,
in its `tcp-client.on-connect`. So an address that doesn't answer holds up no other peer.

Both are done once, for every app that syncs, by a pack, ntwk-peers (`peers/`): see `peers/peers.pact`.

Each node has a key of its own, which it proves itself with, and its person vouches for it with a
signed event ([docs/NODE-KEYS.md](docs/NODE-KEYS.md)). Your key is in one folder on a machine
(`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`), so every node there is yours.

What a ntwk syncs with is up to the node's owner: `sync(sm, keys)` syncs it with my own nodes and with
the nodes of the people with those keys. `ntwk up` syncs everything with my own (`everything`),
taking up any ntwk they have. Each lists its address in `$NTWK_PEERS` (`~/.local/share/ntwk/peers`) and
connects to every other one there: two `ntwk up`s in different homes find each other with no
setup. A node holds a lock on its entry there, `<address>.held`, for as long as it's up, and the others
remove one nobody holds, so a killed node doesn't stay listed. A file with any other name is yours: write an
address in one to list a node elsewhere, and no reader removes it.

Someone else's node: `ntwk peer <host:port> <its node's key>`, and `ntwk sync <ntwk> <their key>` on each side
(`ntwk sync` shows yours on its `key` line).

### Encrypted, between machines

Two nodes that name each other's keys talk encrypted, over plain TCP, and only to each other
([docs/encrypted-sync.md](docs/encrypted-sync.md)). `ntwk key` prints a node's key. Write a file on each machine, in
the peers folder:

```sh
echo 127.0.0.1:7901 ed25519:<the box's key> > ~/.local/share/ntwk/peers/box    # the side that connects, by a tunnel
echo ed25519:<the laptop's key> > ~/.local/share/ntwk/peers/laptop             # the side it connects to
```

It's read every few seconds. Taking a line out closes what's open with that node. A file with only an address
still syncs in plain, for this release: a node takes plain connections from anyone who can reach it, so don't
open its port beyond the machine yet. Add keys only once every ntwk that reads the folder knows them: an older one
takes the whole line for an address.

Not yet: unsubscribing a live connection; dropping plain connections;
learning of a ntwk before syncing it (an invite); withdrawing a vouch.
