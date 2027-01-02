# Principles

The decisions that shape ntwk, with the reason for each, so they don't have to be found
again. Judge a change by these. When a change makes a new decision of this kind, add it
here in the same PR.

Each one says what was decided, why, what it means in practice, and where it was decided.

## The node is only a store

A node checks an event's encoding, id and signature, stores it, and tells whoever is watching. It
never reads an event's body, computes state, or decides what to sync.

**Why:** a core small enough to hold in your head. field-node grew entries, gates, doors,
forwarders and scope indexes, and running one meant meeting all of them.

**So:** anything that depends on what an event *means* belongs in an app, never in the
node. Only actors inside Theater talk to a node.

*Decided 2026-12-20 and 2026-12-21.*

## The core is what every participant must agree on

The core is what a participant has to have in common with the others to interoperate: the node, the event
format, sync, and the client (node, events, identity). What only some apps share is a library of its own,
beside the core in this repo: `accepting/`, `quorum/`.

**Why:** Colin, about accepting: "we could keep it in the ntwk project, but lets move it into its own library
inside there".

**So:** a library has its own crate, package and interface (`ntwk:accepting/...`), and an app that doesn't use it
doesn't have it. The core never depends on one. A library reaches the node through the client, like any app.

*Decided by Colin 2026-12-28 (ticket t-afb2c798e371).*

## A burst is one message

The node tells a watcher about a burst of stored events in one message, not one per event. The message
says the watch has news; the watcher asks the node for it, and until it has, it isn't sent another.

**Why:** an actor's mailbox holds 100 messages, and a full one blocks its sender. An app that admits
more than that in one call waits on the node while the node waits on its mailbox: syncing a store of
more than about 100 events hung for good.

**So:** a watch never has more than one unread message, so no number of events, and no number of
peers sending them, can fill a mailbox. Anything new that tells an actor something per event has to
hold to the same.

*Decided 2026-12-27 (ticket t-9925fd2ccef1): one message per burst. That the watcher asks for the
events is proposed there.*

## No peer can hold up another

What a peer does, or doesn't, touches its own connection only. Each side of a sync says how many bytes it
takes, and is sent no more until it says it has dealt with them. What waits, waits as event ids. An event too
big to go at once goes in pieces.

**Why:** one actor drives all of an app's connections, one call at a time, and Theater's `tcp.send` waits
until the peer reads. So one peer that didn't read stopped the app for all of them: a new connection got no
hello, a closed one wasn't noticed, two nodes with a lot for each other waited on each other for good, and
after 300 s the call trapped and ended the core. It looked like one connection per person, as the peers were
one person's.

**So:** a side sends more than a few bytes only through the protocol, which keeps to what the peer takes. A
bound on each send is the fallback, for a peer too old to say, and a connection a send failed on is closed.
Anything new that waits on a peer inside an actor's call has to be bounded too.

Nor does that actor wait to be connected: it connects with Theater's `tcp.connect-async`, and hears what came of
it as an event. `tcp.connect` waits up to 10 s for an address that doesn't answer, so a machine that was off
stopped the app that long at each try, and two of them for good.

A bound alone was rejected: it cuts off a slow peer that's fine, and two nodes that each have a lot for the
other would cut each other off again and again. So was a queue in Theater's `send`: it would hold a peer's
whole backlog in memory, where here it's ids.

For connecting, a dialer was built and not taken (ntwk PR 23): an actor of its own for each peer, that connects
and hands the connection over. Colin chose the async connector instead: "I'm happy with an async connector".

A tighter bound on `tcp.connect` was rejected in building: it still stops everyone, for each address that's down
and at each try.

*Decided in building, ticket t-bcb3f6823637 (2026-12-29). Connecting: the async connector decided by Colin 2026-12-30
(tickets t-6bf7cecab0bd, t-a5909d583233), the rest in building.*

## Apps compute state

A state machine's state is whatever its app computes from its events. The node holds the
events and nothing derived from them.

**Why:** state machines want different things, and only their app knows what. It's also
what Theater does with an actor's state: the log is the record, and state is rebuilt from
it.

*Decided 2026-12-20.*

## Order comes from ancestry alone

An event's core is its author, its state machine and its parents. There is no arrival
order. Two nodes that hold the same events must reach the same state, whatever order the
events came in.

**Why:** arrival order differs from machine to machine, so state that depends on it can't
be agreed on.

**So:** a rule may depend on an event's past (its ancestors), never on when it arrived.
Consensus is opt-in, for the state machines that need it.

*Decided 2026-12-20.*

## A state machine is named by its genesis

A state machine's id is its genesis event's id. The genesis says what the state machine is,
including how it syncs.

*Decided 2026-12-20.*

## Syncing is a role apps play

The sync protocol is a library with no I/O (`sync/`). An app drives it with its own policy.
The default syncer (`syncer/`) is one app among others, there so `ntwk up` works out of
the box.

**Why:** a chat, a consensus state machine, a big archive and a private group each want
something different from sync. Growing one central syncer's rule language (nesting, scopes)
to cover them all was rejected: it's the argument *against* a central syncer.

**So:** when one state machine needs a different kind of sync, it gets its own syncer, not
a new option in the default one.

*Decided 2026-12-22.*

## Connections are done once, in a pack

`peers/` (ntwk-peers) has the connections of an actor that syncs: connecting, taking connections in, sending
and dropping. The default syncer uses it, and an app's core is to use it too. ntwk-sync still does no I/O.

**Why:** each app's core had a copy, and so did the default syncer. When one address that doesn't answer held
up every peer, the fix was needed in all five. A copy is the cause to fix, not five edits: "not working around problems as
they come up" (Colin, 2026-12-27).

**So:** a core has no tcp code of its own. It hands on the calls Theater makes to its entry, as only an entry
gets those, and is told what was sent and what was dropped, for what it keeps by connection. What it says to
its peers besides the protocol goes through the pack too.

It isn't in ntwk-sync's own pack, so that an actor that brings its bytes another way can still link that.

*Decided in building, ticket t-a5909d583233 (2026-12-31).*

## Nodes encrypt between themselves, and talk only to keys they were given

Sync runs over plain TCP. Each connection makes throwaway keys and encrypts with them (Noise's `NN`), and inside that each
side signs that connection with its node's key. A node takes, and connects to, only keys named in its peers folder.

**Why:** Colin: "maybe we have our nodes encrypt their traffic with a private key, and we populate public keys on our
different nodes", and "I think our ntwks should just operate off tcp connections". A node has a key already, and
signing is all an actor can do with it, so there's no second key. A signature over the connection is no good on
another, so nobody in between can pass it on, as they could when it was over a nonce.

**So:**

- The crypto runs in the guest, in ntwk-sync, which still does no I/O. Theater needs no change. The throwaway keys are
  on the actor's chain, with everything that was said; the node's key never is.
- A connection to a key is never spoken in plain, whatever the other side does. What can't be read in a
  peers file is an error, never plain.
- The folder says which nodes may connect, and the app's policy still says what they get. A vouch lets nobody in by
  itself, as one can't be withdrawn. Taking a line out closes what's open.
- For one release a node speaks plain too: to an address listed without a key, and with whoever connects so. The next drops
  it, and only then is a node that isn't listed kept out.

[docs/encrypted-sync.md](docs/encrypted-sync.md) has the design, and what was rejected.

*Encryption, keys on each node and plain TCP: Colin, 2027-01-01. The design was proposed in ticket t-2197322db3b6, and Colin
read it the same day: "great! I like it, go for it". How a bad line is treated was decided in building, same
ticket.*

## A ntwk's scope is its id's bare hex

On the wire a ntwk is named as every event is there: by the 64 hex of its id, without the `sha256:`.

**Why:** two peers sync a scope only if both call it the same, and nothing fails when they don't. The
default syncer said `sha256:<hex>` and the apps bare hex, so they connected and synced nothing. Bare
hex is what event ids already are on the wire, and what the apps already said.

**So:** a syncer, an app's or the default one, takes the algorithm's name off where it meets its node,
and puts it back there. The library doesn't enforce it: a scope that isn't a ntwk can have any name
its apps agree on.

*Decided in building, ticket t-762a66fbfbf9 (2026-12-27).*

## Apps get events after their parents, from a library

`causal/` hands an app the events of one ntwk, each once all its parents in that ntwk have been
delivered, by depth and then id. What it answers is a function of the events it was given: no clocks,
and no order of arrival.

**Why:** the node admits events without their parents, and this way apps cope with that without each
doing it.

**So:** an app doesn't keep its own map of what waits on what. An event that comes late can belong
before ones already delivered, so an app whose state depends on the order computes it again from
there. A parent in another ntwk never holds an event back once that's known, but its line doesn't say
where it is: the app's rule does, or the parent itself. An unknown one is waited for, and reported as
missing, as a delivery can't be taken back.

*Decided 2026-12-26 (ticket t-d7b05fc31a9e).*

## A node has its own key, and its person vouches for it

Each node makes a key on its first start. It signs what the node works out, and proves the node to
its peers. The person's key signs what the person says, and one event that names the node's key: the
vouch.

**Why:** each producer writes its own output ntwk, so two nodes of one person must be told apart.

**So:** a producer signs with its node's key, never its person's. Policy (who syncs what) is about
people: a peer counts as whoever vouches for the key it proved. The node still never signs. It
answers its key's name, and an actor granted that name signs through the keys handler.
[docs/NODE-KEYS.md](docs/NODE-KEYS.md) has the design.

*Proposed in ticket t-8dfe0479cb21.*

## Every node that runs the rules writes what they accept

Each writes an accepting ntwk of its own, signed with its key, in one format for all apps. Nothing in it
varies, so it follows from the node's key, the rules (by name and version) and the input.

**Why:** the rules are pure, so no node knows better than another, and choosing one to write for all would
need the nodes to agree. And one format means a reader of any app's output reads them all.

**So:** two nodes' accepts of one event are two events that say the same: outputs are compared by what they
accept, and never merged. An app works its output out again at each start and writes what's missing, so
there's nothing to migrate. Rules that come to accept something else get a new version, and with it a
new output. [accepting/README.md](accepting/README.md) has the format.

*Decided in building, ticket t-adc6a01ef41f (2026-12-27), from the principle below that state machines always
write a ntwk.*

## Reusable parts are packs

Shared pieces (`ntwk-sync`, `ntwk-peers`, `ntwk-causal`, `ntwk-client`, `ntwk-accepting`, `ntwk-quorum`) are packs, composed into actors. An
actor is an entry, which owns Theater's callbacks, plus packages.

*Decided 2026-12-22.*

## What a pack does more, it does in an interface of its own

`ntwk-client` answers how far the node's log goes in `ntwk:client/log`, and not in `ntwk:client/node`.

**Why:** two packs are linked if they agree on a whole interface, by its hash. One more function in one that's used breaks every pact that
imports it, here and in each app, also where no one calls it.

**So:** an interface that others import doesn't change unless what it has is wrong. A function that's new goes in another, which only who
uses it names.

*That `head` has one of its own: ticket t-b55dbbcf3b9c, by its plan and that plan's review. That it's so for whatever is added: decided in
building, ticket t-45a036240e1c, for the same reason.*

## Apps own their lifecycle, and every front end has its own node

There is no `ntwk app` command: the `ntwk` CLI runs a node, syncs and debugs. Each front end,
web or CLI, starts its own node and core, and they sync with each other. A front end calls
its app's core, never the node.

*Decided 2026-12-22.*

## Long-lived apps run in Theater, under keeper

Long-lived apps run natively in Theater, under one keeper runtime per machine, a root actor
that starts app roots from a list of packages and starts a dead one again from `init`. They
don't run as processes, or under `ntwk up`.

*Decided 2026-12-24.*

## What says a process is up goes when the process does

A process that lists itself for others holds a lock on its entry, and the system lets go of it however the
process ends. So an entry nobody holds is a dead process's, and whoever reads the list removes it. The peers
folder works this way.

**Why:** a killed process can't clean up after itself, so its address stayed in the peers folder, and every
node that started after dialed it for good. A pid can be another process's by now, and means nothing in another container;
a start time as well would need different code on macOS and Linux. Dropping what refuses for a while takes
a clock and a guess, and would drop a node that's only out of reach: a tunnel that's down, or a port a
container can't get to. A lock is the same call on both systems, with nothing to guess. The apps already lock
their homes this way.

**So:** a reader removes only an entry that says it's held (`<address>.held`). One a person wrote, or an ntwk
from before this, stays, whether or not it answers. An entry's text is still only the address, so
anything that reads the folder goes on working.

*Decided in building, ticket t-1900a8782df3 (2026-12-31).*

## An event's bytes are one buffer, everywhere

Bytes cross between a node, its packs and the host as one `Value::Bytes`, never as a `Value` for each byte.

**Why:** each byte as a `Value` is dozens of bytes, and an actor's memory never shrinks. So a node and its
syncer kept about 400 MB for having once synced events of 900 KB, and test runs of a few nodes were killed at
8 GB.

**So:** every guest is on packr-guest 0.25 or later, which decodes a `list<u8>` to one buffer. What may be as
large as an event is an argument of type `Value` in an `#[import]`, given `Value::Bytes(..)`: packr still turns
a `Vec<u8>` argument into a `Value` for each byte. Bytes are read with `Value::as_bytes()`: a `match` on
`Value::List` finds none. `syncer/tests/memory.rs` holds two nodes to it.

*Decided in building, ticket t-35aca3f83aad (2026-12-31).*

## Names

Inside ntwk's world, drop the `ntwk-` prefix: in prose, packages, actors and state machine
kinds (`tickets-rules`, `agent-core`). Keep it on global names: repos, binaries and crates.

*Decided 2026-12-24.*

## Where it's going: events belong to a ntwk, and state machines are outside it

A ntwk is data: a signed, content-addressed network of events, and sync lives in it. An event is
in one ntwk. A state machine is outside the network: it takes one ntwk in and produces another, whose
events are signed by the node that produced them.

**Why:** a producer with a bug is known by its key, and producers can be compared.

**So:** an event's core is a first line `evt 1` (its type and version), its ntwk, its author, its
parents and its body, and nothing else that could change: that goes in the body. Keys and ids
name their own algorithm. The ntwk stays a line of its own, because a node files an event without
its history. A parent can be in any ntwk, and its line doesn't say which; a state machine's output
names the input events it came from as its parents.

An event has no ntwk line if and only if it has no parents: that's a genesis. The signature is over
`evt-sig <id>`, not the bare id, so it can't be taken to mean something else by that id.

A node admits an event without holding its parents. It checks what the event alone shows: that
it's well formed, its id is the hash of its bytes, and its signature is its author's. Whether
parents exist, depth, order and heads are the reader's job, because what counts as complete is
something only the application knows.

The event and the node are built this way (ticket t-0ac5a07afa05). The rest of the code, and the
principles above, still say "state machine" for both.
[docs/EVENTS.md](docs/EVENTS.md) has the event's format, and why.

*Decided 2026-12-26 (ticket t-4878dc0f06ad).*

## Where it's going: state machines are pure, reduce variety, and always write a ntwk

A state machine is a pure function of its input ntwk: anyone holding the same events gets the same
result. It reduces variety, in Ashby's sense: it takes in many events and keeps fewer, only the
distinctions its readers need. Authors are the only source of variety. Anything the events don't
determine (a time, an order of arrival, the world, a judgment) enters only as an author's signed
event.

Every state machine reads one ntwk and writes another, even one that only filters. A filter writes
an accepting ntwk: each of its events names the input event it accepts as a parent, so the input
keeps its author's signature, and the output is a ntwk like any other, for the next state machine
to read.

**Why:** we never want to build something with non-determinism built in. And input to output, ntwk
to ntwk, is the model to build towards, though writing every output is wasteful.

**So:** a chat is an input ntwk, where any signed event can arrive, and an accepting ntwk of its
valid posts. Each producer writes its own output ntwk, so producers need keys of their own: their nodes'.

Parenthood is the only order, in the output as in the input. An accept's parents are the event it
accepts and the accepts of that event's parents. Where a parent was rejected, they're the accepts of
its nearest accepted ancestors, or the output's genesis if there are none. So every producer's output
has the same shape, the valid part of the input's graph, whatever order the events arrived in.

*Decided 2026-12-26 (ticket t-4878dc0f06ad).*

## Where it's going: one kind of derived ntwk, and they stack

A derived ntwk is the accepts of some rules over some input ntwks. They stack: an input, the accepted
ntwk of an app's rules over it, and, for a ntwk that needs consensus, the accepts of a quorum rule over
its member nodes' accepted ntwks. A quorum rule is monotone: a quorum once reached can't be undone, so
what it accepts is final. Anything else (a ticket list, a chat's order, a page) is a view, worked out by
its reader, not a ntwk.

**So:** whether a derived ntwk syncs is its state machine's choice. It has to reach the nodes that read
it: where everyone reading also runs the rules, as with tickets and agents, it can stay on its node; a
layer above that reads it from other nodes, such as a quorum, needs it synced. The quorum rule is the next
entry.

*Colin, 2026-12-27.*

## Where it's going: consensus is a quorum of member nodes, ordered by ancestry

Where two events can't both win, as with a named tag (Colin: "named deployments like <project-name>:latest"), a
node accepts one only if it descends from the one it accepts now for that name, or it has none yet. An event is final
once a threshold of member nodes have accepted it. The members are a static list of nodes in the ntwk's genesis, by
their keys, not people for now, and the threshold is more than half.

**Why:** Colin: "ordering is determined by ancestry, there is no need for a 'behind' to ever exist".

**So:**

- Every node holds every input event. Only which of two rivals each accepted differs.
- The consensus accept's parents are exactly the member accepts that make the threshold. So it proves itself, and any
  node can compute it.
- A split blocks nothing: the next event, which follows what its writer had seen, is a move for every node, and settles
  it ("the ntwk just keeps moving").
- The first quorum is three nodes on one Mac, 2 of 3, distributed later.

[docs/proposals/QUORUM.md](docs/proposals/QUORUM.md) has the design.

*Colin, 2026-12-28 (ticket t-afb2c798e371).*

## Where it's going: install, don't build

Checking out the repos and building is fine while ntwk is early, but it isn't how people
should get it. Apps are platform-independent wasm, shipped once as packs that any
keeper can run. Host binaries come from `nix profile install` with a binary cache, or as
prebuilt release binaries.

**So:** when a change makes setting up a machine need a checkout, say so in its PR.

*Decided 2026-12-24.*

## Where it's going: packs are distributed as a ntwk

A release of a pack (a Wisp module, or an actor pack with its manifest) is an event in a
ntwk, signed by its author, naming the pack by its content hash. The bytes travel by hash, from
whoever has them, and the hash proves they're the right ones. Loading resolves a name to a hash,
fetches, checks and keeps it.

**So:** getting software is syncing a ntwk, as getting a message is. Which releases count is that
ntwk's state machine's to decide. Native programs (theater-repl, `ntwk`) aren't covered yet.

*Decided 2026-12-27.*

A packs ntwk's creator says who may release each pack. "The first to use a name owns it" would need an
order of arrival, which a ntwk doesn't have. The bytes aren't events: a wasm can be larger than an event may
be, and every node keeps every event. [docs/proposals/PACKS.md](docs/proposals/PACKS.md) has the design.

*This part proposed in ticket t-30076e12b91d.*

## Where it's going: front ends are actors

Front ends start as pages served by actors. The long-term goal is a whole Theater node in
the browser, so a front end is an actor too (Theater ticket t-00d276).

*Decided 2026-12-25.*
