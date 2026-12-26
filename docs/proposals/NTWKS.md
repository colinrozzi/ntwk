# Ntwks and state machines (proposal)

A proposal for Colin to mark up (ticket t-4878dc0f06ad, 2026-12-26). Nothing here is built. It would
replace parts of [CORE.md](../CORE.md): section 8 says which.

**The change in one paragraph.** Today an event belongs to a state machine. Here it belongs to a
**ntwk**: a network of signed events, named by its first one, which says who it syncs with. A ntwk
is only data. A **state machine** is outside it: a function that takes one ntwk in and produces
another, whose events are signed by the node that ran it.

**Decided** (Colin, 2026-12-26): that paragraph; one ntwk per event; the core is `ntwk`, `author`,
`parent`s and `body`, and anything that could change goes in the body; keys and ids name their
algorithm. **Decided later the same day:** a parent can be in any ntwk, with nothing on its line to
say which; and a node admits an event without holding its parents, checking only what the event
alone shows. **Proposed by Colin since, weighed in 1.3:** a first line `evt 1`. Everything else here
is my proposal. Whether the `ntwk` line stays is open again (question 10). The choices I'm least sure Colin would make the same way are the questions in
section 10.

## 1. The event

### 1.1 The bytes

```
evt 1                       what this is, and the version of its format
ntwk <id>                   the ntwk it belongs to (absent on a genesis)
author <key>
parent <id>                 one or more, in any ntwk (none on a genesis)
body <len>
<len bytes>
```

- `<id>` is `sha256:` and 64 lowercase hex. `<key>` is `ed25519:` and 64 lowercase hex.
- Each line ends in one LF. There is one space after the word, and no other white space.
- The lines come in that order. Parents are sorted by their bytes, with none twice.
- `<len>` is decimal, with no leading zero (`0` for an empty body). The body is raw bytes, any at
  all, and the text ends where it does. The node never reads it.

So a given ntwk, author, set of parents and body has **exactly one** text. A node refuses any other
spelling; it doesn't repair it. Sorting is new: today parents are kept in the order given, so one
set of parents can have several texts, and so several ids.

**Parents can be in any ntwk.** There's one kind of `parent` line, and it doesn't say which ntwk the
parent is in. A reader learns that from the parent itself, or from the body (4.3).

Two more things show in the event alone, so a node checks them:

- An event with no `ntwk` line has no parents. (Today's node accepts one that has some.)
- An event with a `ntwk` line has at least one parent. It always has one to name: what its author
  had seen of the ntwk, or the genesis if that's all. (Today tickets has to assume it.)

That at least one parent is *in its own ntwk* is a rule for writers, which readers check. A node
can't.

**The `ntwk` line is a routing claim.** It says where the event is to be stored, listed and synced,
and the author signs it, but the node doesn't check that it's true. A state machine may: once it has
the event's history, it can reject one that doesn't descend from the genesis its line names. Whether
the line should be there at all is open (question 10).

### 1.2 The id and the signature

The **id** is the hash of the whole text, `evt 1` to the body's last byte, written with its
algorithm.

The **signature** is outside the text: the author's, over the id as written (71 ASCII bytes for
sha256). An event travels as its id, its signature and its text. The id is there to name the hash
(which a genesis has no other place for) and to look the event up; the receiver always computes it
again.

Two signatures of one text are the same event, because the id doesn't cover the signature. A node
keeps the first good one.

A real one, signed with a test key (the seed is 32 bytes of `01`). Its id is the `sha256sum` of
these 234 bytes:

```
evt 1
author ed25519:8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c
body 139
kind tickets
name ntwk
sync members
member ed25519:8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394
nonce 00000000000000aa
```

```
id   sha256:a169562d1eb57e1b3844c945ab81d6dee4276f9a2aa2486f83277e23b10cbb8e
sig  6b1b3503c7f2f3e7b46eb15c6315aeba0150af800e0cbe9fe31850b31f876e63
     eed0baf6bde48ae7b3100817033e8bdd91afcf6537a53e7305e643a9849ef701
```

### 1.3 The first line: `evt 1`

It answers two questions, *what is this* and *which format*. They're worth weighing apart.

**The type, `evt`: keep it.** Git is the precedent. Each object is hashed with its type in front
(`commit`, `tree`, `blob`, `tag`), so one kind can never be read as another. That matters more here,
because we sign the hash: a signature over an event's id must not also be a signature over some
other kind of thing. With the word inside the hashed text, an invite or a grant gets its own word
later, and nothing signed as one can be passed off as the other.

**The version, `1`: also keep it, but expect it never to change.** The comparisons pull opposite
ways:

| | what it does | what happened |
|---|---|---|
| **Git** | a type per object, no version | Commits gained headers (`encoding`, `gpgsig`) that old readers skip. Changing the hash is a setting of the whole repository, not of an object |
| **IP** | a version field, first in every packet | It lets a receiver refuse what it can't read. It didn't make moving to version 6 easy; that has taken decades, and Ethernet tells the two apart by its own type field anyway |

Git could do without a version because its readers *tolerate* lines they don't know. Ours refuse
them: that's what makes the encoding canonical and the core small. A strict format needs some other
way to say "this isn't broken, it's newer than you". From IP, the lesson is what a version is *not*:
a way to migrate. It only makes the refusal clean.

The case against is that it's nearly redundant. A new hash or key type names itself, new meanings go
in the body, and a new core could take a new word (`evt2`). That would work, but it's a version
spelled badly. The number costs 2 bytes an event, and can't be added later without being the break
it's for.

So: **`evt 1`**, with these rules.

- A node refuses a version it doesn't know as `unknown-version`, not `malformed`, so that a syncer
  can say "update this node".
- It changes only if the core's own lines change. A new hash, key type, body or sync policy never
  changes it.
- **A ntwk stays in the version of its genesis.** Otherwise one new event would split it into nodes
  that can hold it and nodes that can't, and they'd never reconcile (CORE.md 5.7). A node can't
  always check this (it may not hold the genesis yet), so it's a rule for writers and readers.

`evt 1` also tells new events from today's, which start `ntwk 1`, so one node can hold both (section
7).

### 1.4 Algorithms

A name fixes everything about how its value is made: `sha256` is the hash of the text, in hex;
`ed25519` is that curve, that key encoding, and strict verification. The meaning of a name never
changes. A node refuses a name it doesn't know as `unknown-algorithm`.

- **Hashes don't mix within a ntwk.** The genesis's id fixes the hash, and every event in the ntwk
  has an id made with it. So an event has one id, and sync can go on sorting ids and adding them up.
  Moving to a new hash means a new ntwk.
- **A parent may use another hash**, since it may be in another ntwk. The node never computes a
  parent's id, so a name it doesn't know is fine there. It only has to look like one: a name, a
  colon, and lowercase hex.
- **Keys may mix.** Someone can join with a new kind of key. But nodes that don't know it can't hold
  what it signs, and until they're updated the ntwk is split, as above. Naming the algorithm makes
  this visible; it doesn't make it free.

### 1.5 What it costs

An event with one parent has 242 bytes of core before its `body` line, against 219 today. The names
of the algorithms are most of the difference. Files can't have `:` in their names everywhere, so a
node stores by `sha256/<hex>`, as Theater's store does. Short names (`t-4878dc`) come from the hex.

## 2. The genesis

The first event of a ntwk has no `ntwk` line and no parents. **Its id is the ntwk's id.** Its body
uses the format apps already share: header lines, a blank line, then text.

```
kind tickets                what this ntwk is about: apps read this
name ntwk                   for people
sync members                who it syncs with (section 5): syncers read this
member <key>                with `sync members`: who's in it at first, besides the author
nonce <hex>                 so two alike are two ntwks
```

The genesis can't change, so it holds only what's true for good. Members change by later events. A
new name could too, if an app wants that.

**Leave out the nonce** when two geneses *should* be the same. The id is then a function of the
author and the body, so any node can compute it without being told. That's useful twice below: for a
person's agents (6.3) and for what a state machine produces (3.2).

## 3. State machines

### 3.1 A function from one ntwk to another

A state machine is **rules** applied to one ntwk. The rules are a pure function: events in, bodies
out. They have no clock, no randomness, no keys, no node, and nothing that depends on the order
events arrived in. As a packr package, they'd import nothing.

A **producer** is a node that runs the rules, puts each body in an event, signs it with its own key,
and writes it into the output ntwk. That's an ordinary ntwk: it syncs like any other, and can be the
input of another state machine.

**One ntwk in** has a consequence: *everything the rules need must be in that ntwk*. Tickets that
depend on a project's members, and a chat that depends on a membership, have to be in the ntwk that
says who the members are. I think that's right, and section 6 shows that it simplifies both. It
rules out one membership shared by several chats (question 3).

Parents crossing ntwks doesn't change that. The rules see the events of one ntwk. A parent from
another is an id to them, with nothing behind it: they can pass it on, but can't judge by it. If
they could, their answer would depend on what else the node happens to hold.

### 3.2 Its name

A state machine is named by its output ntwk's genesis:

```
kind derived
from <ntwk id>              the input
rules <hash>                sha256 of the rules' wasm
sync members                who may have the output: its own policy, not the input's
member <key>
```

There's no nonce, so the same author naming the same input, rules and policy always gets the same
id. Other producers join it by that id and write into the same ntwk, each with its own key. Two
people who each start one get two ntwks. They have the same `from` and `rules`, which is what makes
them the same computation.

Costs of naming rules by their hash:

- **Every change to the rules is a new state machine**, bug fixes too, with a new output ntwk that
  has to be produced again from the start. That's honest, as the old outputs came from the old
  rules, but whoever follows the output has to move. The new genesis can say `replaces <ntwk id>`,
  which helps people find it and doesn't move anyone.
- **The hash is of the wasm shipped, not of the source.** ntwk's README notes that `nix build` and
  `build.sh` make different bytes from the same source. Producers have to run the same published
  package, which is where PRINCIPLES.md is going anyway.
- **Today's rules aren't pure.** `tickets-rules` and the others import keys, randomness and the
  node, and hold the sync policy too. The pure part would have to be split out.

### 3.3 An output's parents are what it came from

The rules' result depends on which events they were given, so an output names them, **as its
parents**:

- **input events**: the rules were applied to these and all their ancestors in the input. That's a
  **cut** of the input, and these are its heads;
- **its producer's previous output**, or the output ntwk's genesis for the first. That makes each
  producer's outputs a chain: the latest is at the end, and if it ever signs two different
  histories, the fork shows.

Exactly one parent is in the output ntwk, so whoever holds that one knows the rest are input. The
input's id is in the genesis (`from`).

So provenance is in the core, covered by the id, and the same everywhere. Nobody has to know the
state machine to follow an output back to the events behind it. An output about one event, such as
"this post is at depth 12", names just that event: a **fact**. One about the ntwk so far, such as
"this ticket is done", names the heads: a **state**.

The body holds only the result, and nothing about the producer: no time, no name. **So two producers
given the same input write the same body**, byte for byte. Their events still have different ids, as
the authors and the previous outputs differ.

### 3.4 Comparing producers

Same input parents, same kind and subject, different body: one of them is wrong, and its key says
which node it is. Someone who holds the input, back to its genesis, can run the rules at that cut
and learn which one. Someone who doesn't knows only that they differ, and has to choose whom to
trust.

Facts always line up, since every producer reaches the same ones in time. States often don't: two
nodes that receive events in different orders pass through different cuts. So a producer that has
caught up also writes a **mark**, whose parents are the input's heads and its previous output:

```
kind mark
state <sha256 of the whole state, in a canonical form>
```

When the input goes quiet, every producer reaches the same heads, and their marks must match. One
hash then compares everything. In a ntwk that's never quiet, marks may never line up, and only
running the rules again will check a producer.

What this does and doesn't catch: a broken, out-of-date or lying node, yes. **A bug in the rules,
no**: every producer has it, and they agree. That bug is known by the rules' hash instead.

### 3.5 Late arrivals

Outputs are signed events, so they're never taken back. What a late event does depends on what the
rules look at, and each state machine's rules say which kind they are:

1. **Only an event's past.** The late event gets its own fact, and nothing already said changes.
   Best where it fits: consumers never see a correction.
2. **The past, and things that only grow** ("was its author ever a member?"). A fact may come later
   than its event, once what it waited on arrives, but is never withdrawn. It names both as parents.
3. **The whole cut** ("what's the last status?"). The producer writes a new state at the new cut.
   The old one is still true of its own cut. A consumer takes the last on the producer's chain, and
   must expect it to change.
4. **The whole cut, once it's final.** The rules wait for a quorum (CORE.md 3.6) and only then
   write. No corrections, but nothing comes out while the quorum is away.

An event that's here before its parents isn't in any cut yet (4.2). **A producer writes only about
cuts that are whole**, back to the genesis. Otherwise two honest producers could differ.

### 3.6 When to write outputs at all

Writing them costs signatures, storage and sync, for every producer. In tickets here, 284 of 551
events change a ticket's status or assignee, or open it. At about 520 bytes an output (6.1), that's
about 150 KB for each producer, on an input of 370 KB.

A node that holds the input and the rules gets nothing from someone else's signed answer. It can
compute its own, as every app does now. Outputs are worth writing when the consumer:

- doesn't hold the input, or may not (a public page of a private project's open tickets);
- can't run the rules (a phone, a script, CI);
- is another state machine;
- wants a check on its own answer.

So I'd have apps **run the rules in memory by default, and publish only when someone needs it**. The
outputs are the same; they just aren't signed (question 2).

### 3.7 What isn't a state machine

An agent's runner reads "start this" and writes "it's running, in this session". That isn't a
function of the ntwk: it depends on tmux, git and a machine, and two of them wouldn't agree. It's an
app that **writes into** the ntwk as one of its authors. Tickets' commands and chat's page are the
same. State machines only compute.

## 4. What the node checks, and what readers do

### 4.1 The node: only what the event shows

A node admits an event if it's well formed (1.1), its id is the hash of its bytes, and its signature
is its author's. It answers nothing about the parents, and it doesn't ask. **Whether they exist,
depth, order and heads are the reader's job**, because what counts as complete is something only the
application knows: a chat page can show the last hundred posts, and a verifier needs everything.

CORE.md 3.3 already says this, and today's node already works this way. What's new is saying what
follows from it.

- **History is still tamper-evident.** An id covers its parents' ids, and so, through them,
  everything behind it. Nobody can change or swap an ancestor. What an id doesn't prove is that a
  parent is held anywhere, or ever existed.
- **A node doesn't promise an event's history.** Holding an event says nothing about holding what
  came before it. Whoever needs the history, a verifier or a producer, has to walk it to the genesis
  and say "I can't tell" if there's a gap. "Incomplete" must never be reported as "wrong".

### 4.2 Causal delivery: one shared library

Readers get events before their parents: sync doesn't order what it sends, and a push can overtake a
reconcile. Each app copes by itself today. Tickets, chat and agents each have their own copy of the
same graph (`take`, `placed`, `waiting`, `heads`), and the copies have drifted: tickets judges an
event by its past, while chat judges by arrival order (6.2).

I propose **one library**, a package with no I/O as `ntwk-sync` is, that most state machines use:

| | |
|---|---|
| **in** | a ntwk's events, in any order, as the node reports them |
| **delivers** | each event once, after all its parents in this ntwk |
| **answers** | an event's depth; the order (depth, then id); the heads; whether one event is in another's past |
| **reports** | what's waiting, and which missing events it waits for: what a syncer should ask for |

Two things it doesn't do:

- **It doesn't make the order events are delivered in mean anything.** Concurrent events still come
  in either order. Rules that judge by "what I've been given so far" are still wrong, so they ask it
  about the event's past.
- **It isn't compulsory.** Rules that don't care about order (a count, a set that only grows) can
  read events as they come, and a page can show a waiting post greyed out. That's the reason it's a
  library and not the node.

It also becomes something everything depends on: a change to how it orders events changes every
state machine built on it. It's compiled into the rules' wasm, so their hash covers it.

### 4.3 A parent that isn't here: missing, or elsewhere?

This is the price of a `parent` line that doesn't name a ntwk. When a parent isn't held, **the event
doesn't say whether to wait for it**. It may be an event of this ntwk that hasn't come, or one of
another ntwk that this node will never hold. Guess "missing" and the event waits for ever; guess
"elsewhere" and it's placed at the wrong depth.

In an output ntwk, 3.3's rule settles it. Anywhere else, I propose that an event with a parent
elsewhere says so **in its body**, in a line all apps share and the library reads:

```
cites <event id> <ntwk id>
```

The core stays as decided, and the line also says where to fetch the parent. The costs are 150 bytes
for each such parent, and that a writer can leave it out or lie. An unheld parent with no such line
is waited for. One that is held is looked up, and its own `ntwk` line wins. (Question 4.)

**Ancestry isn't followed through another ntwk.** If an event's only link to another in its own ntwk
goes through an output elsewhere, readers here can't see it, and mustn't let the answer depend on
whether they hold the other ntwk. So an event names what it follows here directly, as well.

### 4.4 Orphans

An event can wait for ever: its parent was lost, or never existed. The node keeps it, as it can't
know. **Cleaning up is the app's decision**, and three things make it harder than it sounds:

- The node has no way to drop an event today. It would need one.
- Peers that still have it offer it again at each reconcile. The one who dropped it has to remember
  its id, as in CORE.md 5.7's tombstones, which aren't built.
- Anyone who can write to a ntwk can make orphans at will, by naming parents that don't exist. They
  cost storage, and a place in each reader's waiting list, but never affect a result.

I'd show what's waiting, and since when, and build no cleanup until it's a problem.

### 4.5 Who may write, and who judges

Unchanged: a node admits any well-signed event, whoever its author. Whether an event *counts* is for
the rules. `member` in the genesis says who may **have** the ntwk. The rules may use the same list
for who may write, as tickets and chat do, or not.

A consumer of an output ntwk picks which producers' keys it believes. The genesis's author is the
obvious default.

## 5. Sync is in the ntwk

The ntwk is the unit of sync: one id, one set, reconciled whole. Today's sync library works on
*scopes*, sets an app names. A scope becomes a ntwk, and nothing has to define it, because each
event says which one it's in.

**The genesis says who it syncs with**, and the syncer reads that from the ntwk's own events:

| `sync` | with whom |
|---|---|
| absent | nodes that prove the author's key |
| `members` | nodes that prove a member's key: the author, the genesis's `member`s, and those added since |
| `anyone` | any node that asks |

Members change by two events that every ntwk shares: `kind ntwk.add` and `kind ntwk.remove`, each
with a `key` line. The rule is tickets' rule today: one counts if its author was a member in its own
past; they apply in order of depth, then id; the last one about a key wins. A person's own nodes
still sync everything of theirs with each other.

A policy's meaning never changes. A new meaning is a new word, and a syncer that doesn't know the
word syncs that ntwk with its owner's own nodes only. A different *method* (gossip, lazy) is also a
new word, with its own syncer.

**What apps stop doing.** Tickets, chat and agents each implement the same `ntwk:sync/app`
interface: about 115 to 125 lines each, plus an index of ids. All three could use the default
syncer. What's left to an app is what only it knows: whom to invite, and through which key to join.

**In step isn't the same as complete.** Reconciling makes two nodes hold the same events. Both may
lack the same parent. So:

- After a reconcile, the syncer takes the library's list of what's missing (4.2) and asks its other
  peers for those ids. That's the `want` frame as it is.
- **Parents elsewhere aren't fetched.** Syncing a ntwk brings that ntwk. An app that wants what a
  parent points to follows the other ntwk, if its policy lets it. An output whose input you may not
  have is the ordinary case.
- **A removal that's still waiting for its parents hasn't taken effect**, by the rule above, and
  meanwhile the syncer would go on serving whoever was removed. It should stop as soon as it holds
  one signed by a member. Being wrong for a while in that direction only delays someone.

**What it costs:**

- **The default syncer has to read some bodies**: the genesis, and `ntwk.add` and `ntwk.remove`. To
  find those, it reads each event's `kind`. Today it reads only cores. The node still reads no
  bodies.
- **Sync's membership rule is a state machine that every syncer must run identically**, built into
  the syncer and named by the word `members`. It's the one that can't be left to apps.
- **It goes against a principle** decided on 2026-12-22: "syncing is a role apps play", where the
  app's policy drives the library. The library and the role remain. The policy moves from the app's
  code into the ntwk's data (question 6).
- **You can't follow part of a ntwk.** The way to split is by audience: what has different members
  is a different ntwk.
- **Nothing is deleted from a ntwk.** You drop all of it or none.

**On the wire**, CORE.md 5.2 to 5.4 stay, and so does `ntwk-sync`, with a ntwk's id where a scope
was, and the event's id sent beside its signature. Ranges are of the hex part of ids, as the hash is
the same throughout.

**Outputs have their own policy.** That's how a private ntwk gets a public summary. It's also how
one leaks: `sync anyone` on the output publishes whatever the rules put in it, and the ids of the
input events it names as parents.

## 6. Worked through

### 6.1 Tickets

**Today.** A project is a state machine, and so is each ticket. Tickets' events don't follow the
project's, so each names its project in its body, and the two sync as one scope.

**Here.** That scope is the ntwk: **one ntwk per project**. A ticket is an event in it, `kind
ticket`, and is still named by its id. What's about a ticket says so. These follow the genesis in
1.2, with ids and keys cut short (all were really hashed and signed; K1 is the genesis's author, K2
its member):

| id | author | parents | body |
|---|---|---|---|
| `a169` | K1 | none | `kind tickets`, `name ntwk`, `sync members`, `member K2`, `nonce` |
| `62c9` | K1 | `a169` | `kind ticket`, `title Close idle connections`, `nonce`, text |
| `d62e` | K2 | `62c9` | `kind comment`, `ticket 62c9`, "It was the timer." |
| `ffbb` | K1 | `62c9` | `kind assign`, `ticket 62c9`, `key K2` |
| `e135` | K2 | `d62e`, `ffbb` | `kind status`, `ticket 62c9`, `status done` |

`d62e` and `ffbb` were written at the same time. K2 may say `done` because `ffbb`, in `e135`'s past,
made them the assignee.

**Parents are the whole ntwk's heads**, not the ticket's. An event then says all that its author had
seen, members included. That has costs: an event waits for everything its author had seen, in other
tickets too; and finding out what's in an event's past means walking the project's history, not one
ticket's. Today's code does that walk only when an event doesn't follow every head, which will be
more often with several agents writing at once. It needs a better index before a project has tens of
thousands of events.

**The state machine**, `tickets-rules`:

- A status, assign, add or remove *counts* by its past: a fact.
- A comment, link or ticket counts if its author was *ever* a member, as today: the second kind in
  3.5.
- They come through the library (4.2), which replaces tickets' own graph.
- A ticket's status and assignee are the last that count in the cut: states.

Two nodes with keys of their own, K3 and K4, run it on those five events. The output's genesis is
`d04a` (`kind derived`, `from a169`, `rules`, `sync members`, `member K4`), and each writes:

| id | author | parents | body |
|---|---|---|---|
| `5f98` | K3 | `d04a` (its previous), `e135` (input) | `kind ticket-state`, `ticket 62c9`, `status done`, `assignee K2` |
| `803a` | K4 | `d04a` (its previous), `e135` (input) | the same 191 bytes |

Same input parent, same body: they agree. Each event is 521 bytes. `e135` alone names the whole
input, since everything else is in its past.

**Late, and out of order.** Say K1 had also written `status open` (`97d3`, following only `62c9`),
and it reaches K3 last. It's at depth 2 and `e135` at depth 3, so the ticket is still done, and K3
writes no new state. Its next mark names `e135`, `97d3` and `5f98` as parents. If K4 gets `e135`
before `ffbb`, it can't judge it: `e135` waits, and K4 writes nothing about it until `ffbb` comes.

**What's better:** members and tickets have one order, so "was a member when they wrote it" can be
asked at last, if we want it. Tickets needs no sync code. **What's worse:** a ticket can't be shared
without its project. That's so today too, but separate machines left it possible.

### 6.2 Chat

**Today** a chat is one state machine, with its members in it and its own sync scope. So it's nearly
a ntwk already. `kind chat` gains `sync members`, and `kind member` becomes `kind ntwk.add`.

| step | event | parents | then |
|---|---|---|---|
| Colin starts a chat | `c0`: `kind chat`, `name team`, `sync members`, `nonce` | none | syncs with Colin's nodes |
| adds Tova | `c1`: `ntwk.add`, Tova's key | `c0` | syncs with Tova's too, who joined by `c0`'s id and Colin's key |
| both post at once | `p1`, `p2` | `c1`, each | the same depth, ordered by id |
| Colin posts | `p3` | `p1`, `p2` | after both |

If `p3` arrives before `p2`, it waits, or a page may show it greyed out. That's the page's choice,
not the node's.

**The state machine**, `chat-rules`: for each post a fact, with the post as its parent: `depth 3`,
and whether it's shown. Each looks only at the past, so a late post never changes one already
placed; it just appears in the middle of the page. The output is almost a copy of the input, so
nobody should publish it. Chat is the case for running rules in memory.

**Removal gets simpler.** CORE.md 3.7 needs two events in two state machines: the removal, and a
checkpoint in the chat. With members in the chat's ntwk, `ntwk.remove` follows the chat's heads, so
**it is the checkpoint**. A chat can say that a removed member's posts count only if they're in the
removal's past. The price is the same as in CORE.md: that rule looks at the whole cut, so a post
already shown can be dropped when the removal arrives. Two members who remove each other at once are
still both out, in chat and in tickets.

**One thing to fix first.** Chat judges a post by who was a member when *this node* placed it, not
by the post's past (`apply` in `rules/src/lib.rs`). So two nodes can differ about a post that
doesn't follow its author's `member` event. An honest chat doesn't write one, but another program
could. Outputs couldn't be compared until this is fixed. Moving to the library would do it.

### 6.3 Agents

Today each runner and each agent is a state machine and a scope of its own. I'd have **one ntwk per
person**, with `kind agents`, no `sync` line and no nonce, so all of a person's nodes compute the
same id and need no introduction. An agent is an event in it, named by its id, and `running`,
`activity`, `stop` and the rest say `agent <id>`. The runner writes there as an author (3.7). The
state machine is what `ls` shows.

**An agent started from a ticket is where a parent crosses ntwks.** Its start names the ticket's
event as a parent, beside the agents ntwk's heads, and its body says `cites <ticket> <project>`
where it says `for <ticket>` now. The link back, from the ticket to the agent, does the same the
other way. The start then provably came after the ticket. And a runner that doesn't hold the project
isn't stuck: the body says the parent is elsewhere.

One ntwk each for agents would let old ones be dropped. But there are 450 events and 321 KB for 54
agents here, so one ntwk is fine for a long time, and a new one can be started when it isn't.

## 7. Migration

**Every event gets a new id**, because its text changes, and an old signature doesn't cover the new
text. So events have to be **signed again by their own authors**. The alternative, one importer
signing for everybody, loses who said what.

That's feasible now, and only now. Tickets' stores on this machine hold two authors, and agents'
three: Colin's key and two runners'. One of those runners isn't a ticket author, and may be on
another machine.

**It can run anywhere, and more than once.** Each old event maps to one new one, which depends only
on it and its ancestors (and, for a ticket's events, on its project's genesis). So nodes that
migrate separately get the same ids. I tried the mapping on a read of the tickets here, without
signing or writing anything:

| | |
|---|---|
| events | 551, in 5 projects; 551 distinct new ids |
| text | 334 KB, then 370 KB |
| each ticket's status and assignee | the same before and after |
| events written at the same time as another in their ticket | none, so the tie-break by id, which *would* change, wasn't tested |
| heads of a project afterwards | 3 to 47, since old tickets don't follow each other |

The last row matters: the first event after migrating follows them all, up to 47 parents (3.7 KB),
once. Today's limit of 16 parents would have to go.

**What breaks:**

- **Names.** `t-4878dc0f06ad` is in commits, PRs, branches and comments. Each migrated ticket and
  agent carries `was <old id>`, and names resolve through it. Ids inside prose stay old.
- **Links between apps.** An agent says `for <ticket>`, and a ticket links `agent:<id>` (39 of each
  here). They have to be mapped together: tickets first, then agents, then the links. The new ones
  are parents too (6.3).
- **`was` stays in the body.** An old event could be named as a parent, since its id is a sha256.
  But the new stores won't hold it, so everything migrated would have a parent elsewhere, for little
  gain.
- **Old nodes.** They refuse `evt 1` as malformed. An app's nodes have to move together.

**Gaps.** The mapping needs an event's ancestors, to know its parents' new ids. An event still
waiting for a parent can't be migrated. The tool lists those and leaves them in the old store. There
are none in the tickets here.

**The order:**

0. Build the library (4.2), and move tickets, chat and agents onto it. This is worth doing whatever
   becomes of the rest: it works with today's events, and it fixes chat.
1. The node, `ntwk-client` and `ntwk-sync` take `evt 1`, and still read `ntwk 1`.
2. The default syncer reads `sync` and members from the ntwk.
3. Chat first: it's the closest, and there's no chat store in the usual place here to carry over.
4. Tickets and agents, together, with a tool that maps and signs. Stop their nodes, run it on each
   machine with keys to sign with, start the new ones. Keep the old stores, read-only.
5. Remove `ntwk 1`.
6. Published outputs, when something needs one. Nothing in 0 to 5 depends on them.

The cheaper choice is to **start again**: new projects, open tickets copied by hand, and the old
store kept to read. It saves the tool and loses the history's place in the new one (question 8).

## 8. What this replaces

In CORE.md:

| section | |
|---|---|
| 2 | "Key, event, state machine" become key, event, ntwk; `<sm>` in the commands is a ntwk |
| 3.1 events | **replaced** by section 1. The common body format stays, and so do citations: parents elsewhere, with `cites` in the body |
| 3.2 named by their genesis | **replaced** by section 2 for ntwks, and 3.2 for state machines. The genesis no longer names dependencies |
| 3.3 admission | stays: it already admits an event without its parents. Adds the canonical encoding, versions and algorithms. Its "unknown" becomes the library's waiting list (4.2) |
| 3.4 order from ancestry | **narrowed**: parents cross ntwks, but order and depth are within one (4.3) |
| 3.5 dependencies move forward | **replaced**: rules depend only on their own ntwk. A parent elsewhere is provenance, and nothing is judged by it |
| 3.6 consensus | stays, as something a state machine's rules do |
| 3.7 removal | **simplified**: one event, not two (6.2) |
| 3.8 the node | stays; `sm` is renamed `ntwk` in `list`, `watch` and `pact/`. State is still the app's, and can now also be published |
| 4 the worked chat | **replaced** by 6.2 |
| 5.1 syncing is a role | **changed**: the genesis named the method; now it names the audience too |
| 5.2 to 5.4 | stay |
| 5.5, 5.7, 5.8 | stay, per ntwk |
| 5.6 parents not held | **replaced** by 4.3 and section 5: a missing one is asked for, one elsewhere isn't followed unless an app wants it. A reconcile no longer counts as bringing them all |
| 7 | question 1 is answered in part by `sync`, and question 5 by `rules <hash>`; question 10 by section 7 |

CORE.md nowhere says that events are held back until their parents arrive. The apps' rules do that,
each for itself, and the library takes it over.

In PRINCIPLES.md, if this is accepted: "Order comes from ancestry alone" (the core it lists), "A
state machine is named by its genesis" and "Syncing is a role apps play" need rewriting. "The node
is only a store" and "Apps compute state" stand. This PR adds only what's decided.

## 9. What's hard, or unclear

- **There's no key per node.** Outputs are signed by the producing node, so that a bad one is known
  by its key. But all of a person's nodes sign with `ntwk-me`: each front end, each spare home, each
  machine. Two of them producing would look like one producer with a forked chain. Producers need
  keys of their own, and some way to say whose they are. `ntwk-runner` is the nearest thing now.
- **Rules at size.** Pure rules over a whole ntwk start again from the first event each time a node
  starts, as apps do now. A producer that trusts its own last mark could start there, but nothing
  defines how to load a state yet.
- **Upgrading rules.** A new hash for every fix (3.2) may be too strict in practice. I don't have a
  better answer that stays honest about what produced what.
- **Rules can't see the difference between slow and lost.** An event that waits looks the same
  either way, and no library fixes that. Someone has to decide when to stop waiting, and it can only
  be the app.
- **Backdating.** A removed member can still write an event whose parents are from before the
  removal. Ancestry can't tell that from a slow network. Only the checkpoint rule (6.2) or consensus
  stops it.
- **Junk.** Anyone who can sync a ntwk can put any well-signed event in it, and it's kept for good,
  since everybody must agree on the set. Orphans are the cheapest kind to make (4.4). CORE.md 5.7's
  tombstones are still the only answer, and aren't built.
- **Signing other hashes.** An event's id looks just like a Theater store ref, `sha256:<hex>`, and
  is one if its text is stored there. So a program that signs a store ref without looking could be
  signing an event. The type word means it can't be signing anything *else*, but nothing should sign
  a bare ref it was handed.
- **Private inputs.** Producers can be compared on an output whose input you can't see, but not
  checked.
- **One membership, many ntwks.** A team with ten chats adds a new person ten times (question 3).

## 10. Questions for Colin

1. **`evt 1`:** is that the line, type and version both, with a ntwk staying in its genesis's
   version? I'd say yes (1.3).
2. **Must a state machine's output be written?** I'd let an app run rules in memory and publish only
   when someone needs it (3.6). Or is the signed output the point, always?
3. **Is it all right that a ntwk holds its own members?** It follows from one ntwk in. Now that
   parents cross ntwks, a chat's event *could* name a shared membership's event as its parent, as
   CORE.md 3.5 had it. But its rules couldn't read it. If teams matter soon, that's the thing to
   relax: rules that take a second ntwk, up to the points cited in the first.
4. **May the body say which parents are elsewhere?** Without `cites` (4.3), a reader can't tell a
   parent that's late from one it will never have. I read "no marking" as being about the `parent`
   line. If it means the body too, each app has to know from its kinds.
5. **Should a node be able to drop an event?** App-level cleanup of orphans needs it, and tombstones
   with it (4.4). I'd wait until it's a problem.
6. **Does the sync policy move into the genesis**, replacing the 2026-12-22 principle that apps
   drive it? And may it never change, short of a new ntwk? I'd say yes to both.
7. **One output ntwk shared by its producers** (3.2), or one for each? I'd share: there's one place
   to follow and compare. Separate ones need no agreement on who may write.
8. **Migrate tickets and agents, or start again?** I'd migrate, as every author's key is still in
   reach. Is the second runner's machine one of yours that's still up?
9. **One ntwk for all of a person's agents**, or one per agent? I'd say one (6.3).
10. **Does the `ntwk` line stay, or is an event's ntwk derived from its history?** Colin is tempted
    to remove it, and isn't convinced either way. This note is written with it.

    *For removing it:* the parents already say it. An event belongs to the ntwk whose genesis it
    descends from, so the line repeats what the history shows, and can contradict it: a well-signed
    event can claim a ntwk it doesn't descend from. Without it there's nothing to contradict, the
    core has one line fewer, and each event is 77 bytes smaller.

    *For keeping it* (the coordinator's case):
    - The node checks only what the event alone shows, and may not hold its parents. Without the
      line, it couldn't say which ntwk an event is in until the whole history had come.
    - Sync needs the ntwk from the event alone: to route it, and to keep a private ntwk from peers
      who aren't in it.
    - Parents cross ntwks, so an event can descend from two geneses. History alone doesn't say which
      is its own.

    *If it stays,* it's a routing claim, as in 1.1: state machines may verify it by ancestry, and
    reject events whose line doesn't match.

    *If it goes,* three things need another answer: a rule for which genesis counts, how a node
    lists and syncs an event whose history it lacks, and how `parent` lines to other ntwks are told
    apart (4.3), which would then need `cites` or something like it.
