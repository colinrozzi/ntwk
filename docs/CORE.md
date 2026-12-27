# ntwk: the core (draft)

A design draft from colin and Claude's conversation of 2026-12-20, to mark up. ntwk is the next
shape of the field: a new project beside field-node, which keeps running the network meanwhile. It starts from what
using a node should feel like, and from that works down to what a node is at its core: a store of
signed events that tells whoever relies on it when something new arrives. How events connect, how
state machines depend on each other, and how events travel between machines are built on that core,
outside it. Nothing here is built. The wire protocol of field release-0.1 stays as it is until
something here replaces a piece of it on purpose.

## 1. Why

field-node works, and the network runs on it, but it is more complex than it should be. To run one
you meet the entry, node, peer, gate, door, reader and public doors, forwarders, the seen chain, the
scope index, site values, gate-keys, `--connect`, blessings, config and runs. Most of these are how
it works inside, not things a user should need. Three more costs showed up in standing one up on a
laptop:

- **Authority lives in two places.** A peer takes a signed `peer.add` in the field *and* a
  `--connect` in the host's manifest.
- **Sync is whole-node.** A peer pulls the other node's whole seen chain. `WANTS` filters on the
  puller's side only (SPEC-node 9.2), so a node can't join one chat without taking everything.
- **The seen chain ties sync to one node.** Cursors are seen-event ids, so a cursor from one node
  names nothing at another (SPEC-node 6). A state machine can only be followed from the node whose
  chain you started on.

And one sync method serves everything, though a chat, a consensus state machine, a big archive and
a private group each want something different from it (5).

The aim: a node a developer can stand up in one command, join one thing with, and build on, whose
core is small enough to hold in your head.

## 2. What a developer sees

The interface is the spec; the internals follow from it.

```
ntwk up                     start my node: makes its key, and blesses my key admin
ntwk open                   one local page: my node, what it holds, my apps
ntwk new chat "team"        make a state machine (its genesis event); prints its id
ntwk invite <sm>            a token someone else can join it with
ntwk join <token>           follow that one state machine, and only it
ntwk post <sm> "hello"      write an event to it
ntwk follows                what I follow, and how each is synced
```

The node has three nouns: **key, event, state machine.** Everything else is outside it.

**Apps are outside the node.** An app is anything that relies on the node to keep its events: it
posts events, lists them, is told when new ones arrive, and computes the state itself. A chat page,
tree-view, an agent and a script are all apps, and so is the CLI.

**Sync is outside the node too.** Getting a state machine's events from other machines, and sending
them its own, is a role an app takes on: a chat app may sync its own chat, and a default syncer
ships for apps that don't (5). Peers are that role's business, not the node's. To the node there is
only one kind of thing outside it, a client of its door, and it doesn't care which roles a client
plays. It runs none of them (NODE.md 2 put a runner in the node; here, running apps is itself an
app's job, 3.8).

## 3. The core

### 3.1 Events

An event is a signed text record whose id is the hash of its text. Its core holds only what the node
needs to check, store and list it. [proposals/NTWKS.md](proposals/NTWKS.md) has the format as built,
each rule and why:

```
evt 1                        what it is, and its format's version
ntwk <genesis id>            the ntwk it's in (absent on a genesis)
author <key>
parent <id>                  one or more, in any ntwk (none on a genesis)
body <len>
...
```

and the author's signature over `evt-sig <id>` beside it. That is the whole core. The rest of this
draft came before that format: its "state machine" is what the format calls a ntwk, and its `sm` is
the `ntwk` line. **Every edge is a parent**; the node
keeps them without knowing what they mean.

`sm` is the one piece of meaning in it. The node lists, notifies and grants access per state machine
(3.8), so it must know which one an event belongs to when it arrives, and that can't be derived: not
from ancestry (a chat event that depends on a membership descends from both geneses, and the parents
may not be held), and not from the body (then the node parses the body to do its one job, a header
in disguise).

**Everything else is in the body**, in a common event format that apps share (header lines, a blank
line, then text, as today's bodies). The core doesn't read it. Two more conventions are about
parents: they are core edges, and only apps know what they mean.

| convention | where | what it says |
|---|---|---|
| `kind <kind>` | body | how apps read the event (`chat.msg`) |
| `time <ms>` | body | when its author says it was made; it orders nothing |
| `sync <method>` | a genesis's body | how the state machine is synced (5.1) |
| the **self-parent** | a parent | the parent with the same author: the author's previous event in this state machine, at most one. Apps find it among the parents |
| a **citation** | a parent | a parent in another state machine: the point in it this event depends on (3.5). Its own `sm` says which |

### 3.2 State machines are named by their genesis

A state machine is named by the id of its first event, its **genesis**. No machine owns it: any node
that holds it can serve it. The genesis says, in its body, what the state machine is:

- its **kind**, which says to an app how to read it;
- what it **depends on**: the state machines its events cite (a chat names its membership);
- whether it uses **consensus**, and over whom (3.6);
- how it is **synced** (5.1);
- its author, which is the root of its authority.

Today's scopes map onto this: a scope is close to a state machine, and an existing scope can be given
a genesis.

### 3.3 Admission checks the signature, nothing else

The node keeps any event it is given that is well formed and whose signature is good. It judges the
event alone. It does **not** require holding the event's parents (SPEC-node 5 step 6 today), and it does
**not** judge who may write (as since 0276). Parents can't be required: as the web of events grows,
holding every ancestor of everything stops being possible.

This check is the node's one guarantee, and it holds whoever hands it the event: an app, a syncer,
or one that is buggy or hostile. A syncer can fail to fetch, or fetch junk that is well signed; it
can never forge an event or change one.

Judging is the reader's, and the reader is an app (3.8). For each event a reader answers one of
three:

- **valid**;
- **invalid**;
- **unknown**: it depends on an event the reader doesn't hold yet. Holding more events only turns
  unknowns into answers.

### 3.4 Order comes from ancestry alone

Arrival order means nothing. "Before" means "is an ancestor of", through parents, across state
machines too: a chat event that cites a membership event comes after it. A state machine's state is
a function of the **set** of events held, so two nodes holding the same set read the same state,
whatever order the events came in. This removes the per-node divergence NODE.md 3 notes for
blessings ("admission order is per node").

The node does keep the order it stored events in, as a local log (3.8), but only so that whoever
watches it can resume where it stopped. That order means nothing to any state machine, and it never
leaves the machine.

### 3.5 Dependencies between state machines only move forward

An event that depends on another state machine **cites** a point in it: one of its parents is an
event in that state machine. The rule, which apps apply (the node only stores the edge):

> An event's cited point in a state machine must include (be equal to, or descend from) every point
> its ancestors cited there.

So a state machine never moves backwards in what it depends on. It also bounds what a reader needs:
the cited state machine **up to the highest point cited**, not all of it, and not its newest state.

### 3.6 Consensus is opt-in

Some state machines have no conflicts: two chat messages never contradict each other, so any set
reads the same. They need nothing more.

Others do: membership, ownership, anything where two events can't both win. These opt into
**consensus** in the hashgraph sense: an event is final when a quorum of the state machine's
participants have signed it or an event descending from it, and virtual voting gives a total order
from ancestry alone (no extra messages). That needs each author's events to form a chain through
their self-parents (so a fork is visible as two events with one self-parent), and parents that name
others' events (gossip about gossip). Both are parents in the core; only the convention differs.

**Today, a quorum of one.** In a trusted network the genesis author's key is the whole quorum:
anything it signs or builds on is final. Later the quorum is a supermajority of participants. The
events, the sync and the readers don't change; only the finality rule does. The order is computed
from the graph and the participants, so it is a library an app calls, not something the node does.

### 3.7 Removal cuts the history

In a state machine without consensus (chat), removing a member is two events:

1. In the membership state machine (which uses consensus), an event removing them.
2. In the chat, a **checkpoint**: an event whose parents are the chat heads its author holds and
   the membership event that removes them (its citation).

> Once a chat holds a checkpoint that removes K, K's events in it are valid only if they are in the
> checkpoint's causal past.

So K can't go on posting from a fork that pretends not to have seen the removal. The cost: a post K
sent that the checkpoint's author hadn't seen yet is dropped. A chat that wants to keep such posts
can opt into consensus, which places each of K's posts before or after the removal.

The removing app writes both events at once; it writes one checkpoint for each chat it follows that
depends on that membership.

### 3.8 The node: a store that tells you when it grows

The node is a storage tool. It checks what it is given (3.3), keeps it, and **tells its watchers when it
stores new events**, so the apps and syncers that rely on it can update. Everything
it does follows from an event's core and its signature, never from its body.

What it offers, over its local door:

```
admit <event>             check it (3.3) and store it; answers its id, or why not
get <id>...               the events, by id
has <id>...               which of these it holds
list <sm> [after <pos>]   the ids it holds in a state machine, in the order it stored them
watch [<sm>...] [<pos>]   a message when events are stored from now on (or since <pos>)
news <watch> [after <pos>]  what a watch has: <pos> <id> <sm> <author> <parents>, for each event
```

As a Pact interface, for actor clients: `pact/` in this repo (`ntwk-types` and `ntwk-node`). A
watcher is told by message, not by a call back into it: a watcher that admitted an event while the
node was calling it would deadlock, each waiting on the other. `node/` implements it, in Rust.

**One message, however many events.** The message only says that a watch has news. The watcher asks
for it (`news`), and until it has, the node sends that watch no other. A mailbox holds a limited
number of messages and a full one blocks its sender, so with a message per event, an app that
admitted a burst of them in one call would deadlock the same way: the node waiting on its mailbox,
and it on the node. `ntwk-client` does the asking: an app hands it the message and gets the events.

**`watch` resumes.** Each stored event gets the next position in the node's local log (3.4). A
watcher that restarts, or loses its connection, asks for everything since the last position it saw,
so a missed notification costs nothing. This is the seen chain's last job: the node's own log, for
local watchers, not a way to sync between machines.

**Access per state machine.** The node gives each app and syncer access to the state machines it
was granted, to list, watch, read or admit, and nothing else. A private chat's syncer can never
touch another state machine. That replaces `private/` as the privacy line inside a machine; where
the grants come from is open (7, question 6).

**State is the app's.** An app reads the events and computes the state, valid, invalid and unknown
included, and two apps may read one state machine differently (one shows a removed member's
messages greyed out, another hides them). Readers shared between apps are a library, not part of the
node.

**Running apps is an app's job too.** Deploys as events (NODE.md 6) survive as a **runs** state
machine with consensus (a quorum of one: the node key), and a runner app that follows it, reads it,
and starts what it says, under the grants it names, within what its host allows.

## 4. Worked through: a chat

Colin's node, Tova's node, Lux's node; Dana's node joins a week later. M is a membership state
machine (consensus, quorum of one: Colin); C is a chat (no consensus) that depends on M. Both use the
default syncer (5.2). "Holds" is what each node's store holds; the syncers move it.

| step | events | who holds what | what each reads |
|---|---|---|---|
| 1. Colin makes M and C | `m0` (genesis M: members colin); `c0` (genesis C: kind chat, depends on M) | Colin: M, C | C: empty |
| 2. Colin adds Tova, invites her | `m1` (add tova; parent m0, its self-parent): final at once (quorum of one) | Colin | M: colin, tova |
| 3. Tova joins C, from Colin's node | none | Tova's syncer reconciles C with Colin's, then M up to the highest cited point | the same as Colin |
| 4. Tova posts | `t1` (parents c0, and m1: its citation) | Tova, then Colin: her node notifies her syncer, which pushes it | `t1` valid: tova is a member at m1 |
| 5. Colin adds Lux; Lux posts twice | `m2` (add lux); `l1`, `l2` (each with parent m2, its citation) | all three | `l1`, `l2` valid |
| 6. Colin removes Lux; Lux posts at the same time | `m3` (remove lux, final); `k` (checkpoint: parents the chat heads Colin holds, `l2` among them, and m3); `l3` (parents l2, its self-parent, and m2), made before Lux saw `k` | all three, in any order | `l1`, `l2` valid (in `k`'s past); `l3` invalid (not in `k`'s past) |
| 7. Lux tries again | `l4` with parent k must cite M at m3 or later (3.5), where he is no member; `l4` with self-parent l3 only is not in `k`'s past | all | `l4` invalid either way |
| 8. Dana joins a week later, through Tova | none | Dana's syncer reconciles C with Tova's, then M up to m3 | the same as everyone: no arrival order, the same set |

Every node reads the same chat from the same set; nothing depended on which event arrived first, and
no node needed anything outside C and M up to m3.

## 5. Sync

### 5.1 Syncing is a role

A **syncer** is whatever app syncs a state machine: a separate one such as the default (5.2), or the
same app that reads it. It gets the state machine's events from other machines and admits them to
its node; it watches its node and sends what's new to them. It holds only the grants that takes:
connects to its peers, a key to prove itself with, and the node's door for the state machines it
serves. To the node it is a client like any other. How it syncs is its own business, because state
machines want different things:

| state machine | what it wants from sync |
|---|---|
| a chat | push live, reconcile on reconnect (the default, 5.2) |
| a consensus state machine | gossip with random participants, so gossip about gossip spreads fast |
| a big public archive | lazy: fetch only what an app asks for, never the whole set |
| a private chat | only with members, over a channel only members can open |
| a tiny config | just send everything; reconciling is overkill |
| a dependency | only up to the cited point (3.5) |

Two machines must speak the same method for a state machine, or they can't sync it. So **the genesis
names its method** (`sync <method>` in its body); a syncer reads it, the node doesn't. A dependency is
synced by its own method, not by the method of the state machine that cites it. **A default syncer
ships with the node** (5.2), for any state machine that names no method, so `ntwk join` works out of
the box.

A syncer keeps whatever index its method needs in its own directory, built from the node's `list`
and kept current by `watch`, and rebuilds it if it's lost. The node keeps no index for any method.

### 5.2 The default syncer: reconcile and push

Two modes:

- **Catching up: reconcile.** When two syncers connect, and every few minutes as a safety net, they
  reconcile each state machine both serve (5.3). Afterwards each node holds the union.
- **Staying up to date: push.** While connected, a syncer sends each event its node stores (it
  watches the node) to every connected peer that serves that state machine. A peer whose node holds
  it already ignores it. Push keeps nodes current; reconciling makes a lost push, a restart or a
  week offline cost nothing. It is also the gossip that consensus needs (3.6): an event written after
  a sync names what that sync brought as parents.

### 5.3 Reconciling one state machine

Range-based set reconciliation (Meyer's RBSR; Negentropy is one implementation):

1. Both sides sort the ids of their events in the state machine. Ids are sha256 hashes, so they
   spread evenly over the id space, and ranges of it balance without any index of time (`time` is in
   the body anyway).
2. The initiator sends one fingerprint for its whole set. Equal: done, in one round trip, 49 bytes.
   That is the common case for two syncers that have been pushing to each other.
3. Otherwise it splits its set into **16** ranges of about equal count and sends a fingerprint of
   each. The other side compares each with its own: an equal range is skipped; a range that differs
   is split again into 16, or, when it holds at most **32** ids, sent as a list of them.
4. A side that receives an id list knows both sides of that range: it sends the events the other
   lacks, and asks for the ones it lacks.
5. It ends when a message holds nothing but skips.

**The fingerprint** of a range is `sha256(sum of its ids mod 2^256, its count)`, cut to 16 bytes.
A sum, not XOR: with XOR, two equal ids cancel. A sum can be kept up to date as events arrive, so the
syncer keeps one per chunk of its index, and a range's fingerprint costs O(log n), not a read of the
range.

A peer that crafted a collision would hide events from you, which it can do anyway by not sending
them. Reconciling never makes a node accept anything: every event is still checked on admission
(3.3). The defense against a withholding peer is a second peer.

### 5.4 What it costs

Simulated (`tools/recon-sim.py`): two sets sharing n events, differing by
d, split evenly between the two sides, starting with one fingerprint of the whole set. Every
difference was found in every run.

| events (n) | differing (d) | round trips | bytes exchanged |
|---|---|---|---|
| any | 0 | 1 | 49 (one fingerprint) |
| 10,000 | 10 | 5 | 17 KB |
| 100,000 | 10 | 5 | 22 KB |
| 100,000 | 100 | 5 | 156 KB |
| 1,000,000 | 10 | 6 | 27 KB |
| 1,000,000 | 1,000 | 6 | 1.4 MB |

Round trips grow with the log of the history (base 16); bytes grow with the difference. Most of the
bytes are fingerprints of ranges that turn out equal. A branching of 8 saves about a third of the
bytes for one more round trip; ranges' bounds sent as the shortest prefix that separates them
(Negentropy's trick) would save more. The events themselves (about 350 bytes each) come on top.

### 5.5 Which peers, for which state machines

A syncer reconciles a state machine with every connected peer that serves it. On connecting, each
side asks the other about the state machines it serves; one the peer doesn't is answered
`unknown sm`, and costs nothing more. Asking tells the peer what you follow: fine between machines
that trust each other, a question for open networks (7, question 1).

### 5.6 Parents a node doesn't hold

A parent in the same state machine comes with the next reconcile. A parent in another state machine
is a citation: the syncer follows that state machine as a dependency (3.5), by its own method,
whole for now. Fetching only up to the cited point is a later saving, for dependencies too big to
hold whole.

### 5.7 Both sides must agree on what belongs in the set

Reconciling converges only if both sides agree on which events belong. A side that refuses an event
its peer keeps is offered it again on every reconcile. So for the default syncer, **every
well-signed event naming the state machine in `sm` belongs**, whatever its body.

A syncer that won't admit some events (spam, or what its apps find invalid) keeps their **ids** in
its own index instead, as tombstones that count in its fingerprints, and answers `refused` when
asked for one. A peer that holds the same ids never offers them again. A peer that doesn't asks once
per reconcile and is told `refused`: one differing range, a few hundred bytes. Other methods settle
this their own way.

### 5.8 On the wire

Between two default syncers:

```
-> recon <sm> <message>           start, or answer, a reconcile of one state machine
   message: ranges in order, each <upper bound> fp <16 bytes hex> | ids <id>... | skip
<- recon <sm> <message>           ... until one side sends only skips
-> events <event>...              the events the other lacks
-> want <id>...                   the ones it lacks; refused <id> for a tombstone
-> push <sm> <event>              live: one event its node just stored
```

## 6. What this replaces

| today | here |
|---|---|
| the node syncs (peer, gate, doors inside it) | the node stores and notifies; apps sync, outside it, themselves or through the default syncer |
| a peer pulls the whole node, `WANTS` on the puller's side | sync per state machine, by the method its genesis names |
| cursors are one node's seen-event ids | set reconciliation (5.3) with any peer, push while connected; the seen chain only resumes local watchers |
| admission needs every parent held | admission checks the signature and id; readers say valid, invalid or unknown |
| blessings judged in each node's admission order | order from ancestry; consensus where a state machine opts in |
| a runner and its apps inside the node (NODE.md 2, 6) | apps outside, computing their own state from the node's events; the runner is one of them |
| `private/` and the gate as the privacy line | access per state machine inside a machine; a state machine never reaches a machine that doesn't follow it |
| scopes | state machines named by genesis |
| headers for scope, kind, time, parents and links | a core of `author`, `sm` and `parent`; the rest in the body, by a common format apps share |

## 7. Open questions

1. **Who may fetch.** Following one state machine is a convenience. Keeping a state machine from
   machines that aren't in it is a syncer's job now: it decides whom it serves, per key, and for a
   private state machine it reads the membership to know.
2. **Invalid events.** Whether the default syncer admits everything well signed (simple, and every
   node reads the same) or tombstones what its apps find invalid (5.7).
3. **The invite.** What a token holds: the genesis id, a peer for its syncer, and perhaps the
   membership event that lets the joiner in.
4. **Consensus.** Which algorithm (hashgraph's license and patents are to check; DAG-based BFT
   protocols such as Aleph and Bullshark are the same family); how a change of participants takes
   effect (at a later round, not at once); liveness when participants are offline, and whether
   voters (say, the hosting machines) can be fewer than writers.
5. **How a kind is read.** Apps read (3.8), so a kind is a convention between apps: a name, a spec,
   and a library. Whether a genesis should name its reader (a package by sha256) so apps agree on one
   reading, or apps should be free to read differently.
6. **The node's grants.** Which app or syncer may read or admit which state machine (3.8): a file
   the machine's owner writes, or a state machine of the node's own with consensus (a quorum of one:
   the node key), as blessings were (NODE.md 3). What remains of blessings and config once peers are
   a syncer's.
7. **Finding peers.** An invite names one. Finding machines that serve a state machine you know only
   by its id is a syncer's problem, or a small service of its own.
8. **The local door.** What it speaks (the line protocol as today, HTTP, or both), and whether an app
   signs its own events or the node signs for it with a key it holds.
9. **`list` as a `watch` from the past.** `watch(sms, since 0)` replays a state machine and then
   goes on live, so `list`, `page` and `head` could go, with no gap between listing and watching,
   and backpressure from `on-stored` returning. It needs a `live` flag on `on-stored` (caught up),
   and costs clients that can't take callbacks (a script over rpc) a helper or the line door.
10. **Migration.** Existing scopes get a genesis; field release-0.1 nodes keep syncing whole while
   new ones sync per state machine.
