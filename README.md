# ntwk

A network of signed events, grouped into state machines, and the node that keeps them.

The core is small on purpose. A **node** is a store: it checks an event's signature and id, keeps
it, and tells its clients each time it stores one. Everything else is outside it:

- **apps** read the events and compute the state themselves;
- **syncers** (a role an app takes on, or the default syncer) move a state machine's events between
  machines, each by the method the state machine's genesis names.

An event's core is `author`, `sm` (the state machine it belongs to, named by its genesis's id) and
`parent`s; everything else is in its body. Order comes from ancestry alone, never arrival.

ntwk is the next shape of colinrozzi/field and field-node, which keep running the network meanwhile.
So far one machine, no sync: the node, and a first app behind the `ntwk` command.

## Try it

```sh
./build.sh                      # needs nix, and Theater checked out at ../theater
cmd/target/release/ntwk up      # in one terminal: runs the node and the cli app

ntwk new lobby                  # in another: start a chat
ntwk post lobby hello
ntwk follows lobby              # what it holds, then each new post as it lands
ntwk help
```

Only actors talk to the node. `ntwk up` hosts a Theater runtime with two: the node, and the cli
app, which signs with a key the keys handler holds and calls the node's exports. Every other
command hands its words to the cli app through `up`'s socket. Everything lives in `$NTWK_HOME`,
or `~/.local/share/ntwk`.

## Layout

```
docs/CORE.md        the design draft: the core, a chat worked through, sync, open questions
pact/               the node's interface: ntwk-types, ntwk-node
node/               the node, a Rust actor, and host/ tests that run it on a real runtime
cli/                the first app: chats as events (new, post, read, follow)
cmd/                the ntwk binary: `up` hosts both, every other command is a client of it
tools/recon-sim.py  a simulation of the default syncer's set reconciliation (docs/CORE.md 5.4)
```

Check the interface with pack's `pact` (colinrozzi/pack): `pact check-dir pact/`.
