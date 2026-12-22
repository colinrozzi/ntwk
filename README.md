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

Only actors in the node's runtime can call it, so wherever apps run, a node runs beside them, and
nodes reach each other by syncing. `ntwk` is a node with a terminal attached: for
starting one, syncing it with others, and looking inside, not the way apps run. `ntwk up` hosts a
runtime (ntwk-host) with the node and the cli actor, which signs with a key the keys handler holds;
every other command hands its words to the cli actor through `up`'s socket. Everything lives in
`$NTWK_HOME`, or `~/.local/share/ntwk`.

Apps live in their own repos and bring their own node through ntwk-host: ntwk-chat is the first.

## Syncing

A host that wants its node kept in step starts the default syncer beside it (`ntwk up` does). It
syncs per state machine: two syncers prove their keys to each other, each names the machines it
syncs and may serve to the other's key, and for each machine both named they reconcile (the sum
and count of its ids under a hex prefix, split 16 ways until a range holds 32 or fewer, then the
ids themselves) and push each new event from then on. Nothing of any other machine is offered,
fetched or accepted on that connection. See `syncer/actor/src/lib.rs`.

What a machine syncs with is up to its owner: `sync(sm, keys)` syncs it with my own nodes and those
keys' nodes. Keys are one folder per person (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`), so every
node of mine has the same node key, and `ntwk up` syncs everything with them (`everything`), taking
up any machine they have. Each lists its address in `$NTWK_PEERS` (`~/.local/share/ntwk/peers`) and
connects to every other one there: two `ntwk up`s in different homes find each other with no
setup. Someone else's node: `ntwk peer <host:port>`, and `ntwk sync <sm> <their node key>` on each
side (`ntwk sync` shows a node's key).

Not yet: unsubscribing a live connection; encryption; binding the handshake to the connection;
learning of a machine before syncing it (an invite).
