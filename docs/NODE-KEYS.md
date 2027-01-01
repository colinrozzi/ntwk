# A key per node

Every node has a key of its own, and its person says so with a signed event (ticket t-8dfe0479cb21).

**Why:** each producer writes its own output ntwk, and a producer with a bug is known by its key
([PRINCIPLES.md](../PRINCIPLES.md)). When every node signed as its person, two nodes of one person
couldn't be told apart.

## Two keys

| | whose | signs |
|---|---|---|
| the person's, `ntwk-me` | one per person, on all their nodes | what the person says: a post, a ticket |
| the node's, `ntwk-node-<uuid>` | one per node | what the node works out: a state machine's output; and its proof of itself to peers |

A node makes its key the first time it starts, and keeps the key's **name** in its folder, in the
file `key`. The key itself is in the key folder with the others, held by Theater's keys handler. An
actor that read a key from a file would put it on its own chain, where every host call is recorded.

So the same folder is the same producer after a restart, and a new folder is a new one. A node whose
key is gone says so and doesn't make another: it would become a different producer without a word.
It still starts and stores events, as a store needs no key.

Don't run two copies of one node's folder on one machine: they'd be one producer in two places.

## The vouch

A person ties a node to themselves with one event, a **vouch**: a genesis they sign, whose body
names the node's key.

```
evt 1
author ed25519:<the person's key>
body 87
kind node
key ed25519:<the node's key>
```

Nothing in it varies, so writing it again gives the same event. Whoever knows both keys can work out
its id, and asking a node whether it `has` that id answers "is this producer theirs?".

It's a genesis, so each node has a ntwk that's about it. What else is said about the node later (a
name, that it's withdrawn) can go there, and needs no change to the vouch.

A vouch says what the *person* claims. Anyone can vouch for any key, so it's proof that the node is
theirs only along with a proof by the node's key, as in the handshake below.

## To peers

The default syncer proves itself with its node's key, and its hello carries the vouch. The other side
checks that the person signed the vouch, that it names the key in the hello, and that the peer can sign
with that key. A vouch is public, so having a copy of one gets nobody in. On an encrypted connection the node's
key has to be listed too, by whoever takes the connection ([encrypted-sync.md](encrypted-sync.md)).

Policy is about people. The key an app's `knows`, `offer` and `take-up` are given is the vouching
person's, or the peer's own when it shows no vouch. So "my own nodes" are the ones I vouch for, and
`ntwk sync <sm> <key>` names a person and covers every node of theirs. An app that proves itself with
its person's key and shows no vouch, as apps do today, is still that person.

## For an app

```
identity.node-key()                     { name, key }, from ntwk-client
node.publish(name, ntwk, parents, body) signs with it, as with any key
```

The app's keys grant must cover the name. A host asks `Host::node_key` and grants exactly that name.
An app that spawns its node as a child can grant `ntwk-node-*`, as the node's own manifest does.

## The choices

- **The node doesn't sign.** It answers its key's name, and the producer signs through the keys
  handler. The node stays only a store, and only actors granted the name can sign as it. A `sign` on
  the node would have let every caller do so, as the node has no grants yet.
- **The key is in the key folder, not the node's folder.** The keys handler has one folder for a whole
  runtime, and a runtime can have many nodes (keeper's does). A key folder per node would also have
  given each node its own `ntwk-me`.
- **The person's key signs the vouch at the syncer's start.** So the default syncer is granted
  `ntwk-me`, which it wasn't before.

## Not yet

- Withdrawing a vouch: a node whose key is stolen passes as its person's until this exists.
- `ntwk-node-*` covers every node on the machine, so an actor granted that can sign as any of them.
