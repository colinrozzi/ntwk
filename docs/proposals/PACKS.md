# Packs

How a Wisp module or an actor pack gets from its author to whoever runs it: a release is an event in
a ntwk, and the bytes follow by hash (ticket t-30076e12b91d). Releases, tags and fetching are built, in
[pack-registry](https://github.com/colinrozzi/pack-registry); loading from the REPL and from keeper isn't. That
distribution is a ntwk is Colin's (2026-12-27); the rest is proposed. Native programs stay with the installer.

## The decision

**A packs ntwk's creator says who may release each pack.** Its genesis names it, and four more
kinds of event count in it (an `<id>` and a `<key>` are as in [EVENTS.md](../EVENTS.md)):

| event | written by | body |
|---|---|---|
| `publisher` | the creator | `pack <name>`, `key <key>`: this key may release this pack |
| `remove` | the creator | the same: it no longer may |
| `release` | the creator, or a publisher of that pack | below |
| `tag` | the same | below |

**Why:** "the first to use a name owns it" needs to know who was first, and a ntwk has no such order: two
nodes could each see a different first. With one key handing out names, no agreement is needed. Whoever
wants to hand out names themselves starts a packs ntwk of their own. A machine follows one.

A release is judged as tickets judges what a member writes: by what its author had seen, the events it
descends from.

## A release

```
kind release
pack counter
version 1.2.0
type actor
hash sha256:<of the wasm>

initial_state = "start counter.wisp"

[[handler]]
type = "rpc"
```

- **`type`** is `module` (the bytes are one Wisp source file) or `actor` (a wasm).
- **After the blank line**, for an actor, is its Theater manifest without `name`, `version` and `package`,
  which the release already says. Its handlers and permissions are the grants the actor needs. What differs
  by machine is left as `{home}` and `{sync}`, as in keeper's list. A module has none: it runs with its
  session's grants.
- **`version`** is a name, not a number: nothing compares two. So what's latest is said, by a tag (below).
- **A version is released once.** A release that follows an accepted one of the same pack and version
  doesn't count. Two made without seeing each other both do, and if they differ in hash or manifest, loading
  that version is an error that lists them.

## A tag

`counter:latest` is a tag: an event that a pack's publisher, or the creator, writes to name one of its releases, and
moves by writing the next. That there are such names is Colin's (2026-12-28), and replaces "there's no latest". Nodes
that have synced different tags would load different things, so a tag only counts once it's final: accepted by a quorum
of the member nodes that the packs ntwk's genesis names ([QUORUM.md](QUORUM.md)).

## The bytes

They aren't events. A node refuses an event over 1 MiB, and `tickets-core.wasm` is already larger. Every
node also keeps every event for good, while bytes are wanted only where the pack is loaded.

So the app, pack-registry, with a node like any app's, syncs
the releases, and fetches bytes when asked for them: it asks the peers it syncs that ntwk with for a hash,
and any that has the bytes sends them, in pieces. It hashes what arrives, and drops it and asks another peer
if it's wrong. Otherwise it keeps the bytes in its own folder, named by hash, and hands them to Theater when
spawning. Peers needn't be trusted, and what was fetched once loads with no peer up. Until someone has
fetched a release, only its author's node has the bytes.

## Loading

A pack is named in one of three ways:

- `pack:counter@1.2.0`: the accepted release of that version, and so its hash and manifest.
- `pack:counter:latest`: the release that tag names, once it's final.
- `pack:sha256:<hex>`: those bytes, whoever released them. The hash is all the proof needed.

**From the REPL**, all work by calling the pack-registry actor, so a session that may not call it can't
load from it:

```lisp
(require list "pack:list@1.0.0")       ; or "pack:sha256:..."
(spawn-actor "pack:counter@1.2.0")     ; with the release's manifest
(spawn-actor manifest)                 ; yours, whose package = "pack:sha256:..."
```

A bare hash says nothing about grants, so the last form takes a manifest. `spawn-actor` hands Theater the
manifest and the bytes, which it takes today, so the runtime needn't know about packs.

**From keeper**, `package` and `spawns` in its list take the same names. The keeper has the pack-registry app
built in, and gets everything on the list through it before it starts the apps, so its runtime still spawns only
what's on the list. A spawned pack goes by its release's name, as it goes by its file's name now.

**Grants:** naming a version accepts the grants its release asks for, and a release can't change once it's
signed. An entry in keeper's list that gives handlers of its own is granted those instead. Either way,
Theater lets no actor grant more than it has.

## The limit

`remove` stops an honest publisher. One whose key was stolen can sign a release that doesn't follow the
removal, and it counts. If it's of a version that exists, that version becomes an error, but a node that
hasn't got the real release yet loads the false one. `pack:sha256:` isn't affected. Refusing such a release
takes nodes that agree the removal counts and it doesn't: a job for a quorum rule (ticket t-0b8bcf).
