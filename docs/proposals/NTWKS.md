# Ntwks and state machines (proposal)

For Colin to mark up (ticket t-4878dc0f06ad). Nothing here is built. *Decided* means by Colin,
2026-12-26. The rest is proposed.

A **ntwk** is data: a signed, content-addressed network of events. Sync lives in it. A **state
machine** is outside it: it takes one ntwk in and produces another. *Decided.*

## The event

```
evt 1                 what it is, and its format's version
ntwk <id>             the ntwk it's in (absent on a genesis)
author <key>
parent <id>           one or more, in any ntwk (none on a genesis)
body <len>
<len bytes>
```

*Decided:* the lines (but see questions 1 and 2), one ntwk per event, parents in any ntwk with
nothing to say which, and that anything that could change goes in the body.

One event has one encoding, and a node refuses any other:

- An id is `sha256:` and 64 lowercase hex. A key is `ed25519:` and 64 lowercase hex.
- Lines come in this order, with one space after the word and one LF at the end.
- Parents are sorted by their bytes, with none twice.
- The length is decimal, with no leading zeros. The body is raw bytes, and the text ends with it.

The **id** is the hash of the whole text. The **signature** is outside the text: the author's, over
the id as written. The id covers the parents' ids, so history is tamper-evident.

A new hash or key type is a new name, not a new version. All of a ntwk's events use the hash its
genesis's id names, so changing hash means a new ntwk.

**Why `evt 1`.** Git hashes each object with its type, so one kind can't pass for another. We sign
the hash, so we need that too. Git has no version, because its readers skip lines they don't know.
Ours refuse them, so they need a way to say "newer than me", not "broken". IP's version field does
that, and also shows the limit: it made refusing clean, not migrating easy. I'd keep both, and
expect the `1` never to change.

## What a node checks

Only what the event alone shows: it's well formed, its id is the hash of its bytes, and its
signature is its author's. It admits an event without holding its parents. *Decided.*

Whether parents exist, depth, order and heads are the reader's job, because what counts as complete
is something only the application knows. *Decided.*

The `ntwk` line is a routing claim. A state machine may check it by ancestry, and reject an event
that doesn't descend from the genesis it names.

## The genesis

A ntwk's first event. It has no `ntwk` line and no parents, and its id names the ntwk. Its body:

```
kind tickets          what the ntwk is about, for apps
name ntwk             for people
sync members          who may have it, for syncers: members, anyone, or (absent) the author only
member <key>          the first members, besides the author
nonce <hex>
```

Members change by events in the ntwk: `kind ntwk.add` and `kind ntwk.remove`. So a syncer needs only
the ntwk to know whom to sync it with. The ntwk is synced whole, as CORE.md 5 does a state machine.

## State machines

Rules are a pure function of one ntwk's events: no clock, no keys, no arrival order. A state machine
is named by its output ntwk's genesis:

```
kind derived
from <ntwk id>
rules <hash>          of the rules' wasm
```

- The node that produces an output signs it. *Decided.*
- An output's parents are the input events it was derived from. *Decided.* I'd add the producer's
  previous output, so each producer's outputs form a chain.
- The body holds only the result. So two producers with the same input parents must write the same
  body. If they don't, one is wrong, and its key says which node it is.
- Outputs are never taken back. When a late event changes the answer, the rules write a new output.
  Rules that can't live with that wait for a quorum (CORE.md 3.6).

**Tickets:** one ntwk per project, with its members and all its tickets in it. A ticket is an event,
named by its id. Its status is the last one that counts, by depth and then id. The output is
`status done`, with the status event as its parent.

**Chat:** one ntwk per chat, members included, much as today. Removing someone takes one event, not
CORE.md's two: the removal follows everything its author had seen, so it's the checkpoint too.

## What this replaces in CORE.md

| section | |
|---|---|
| 3.1, 3.2 events, genesis | replaced |
| 3.3 admission | stays. It already admits events without their parents, and so does the node |
| 3.4 order | stays, but within one ntwk |
| 3.5 dependencies | replaced: rules read one ntwk, and a parent elsewhere is only provenance |
| 3.7 removal | one event, not two |
| 3.8 the node | `sm` becomes `ntwk` |
| 4 the worked chat | goes |
| 5.1 syncing is a role | the genesis now also says with whom |
| 5.6 parents not held | replaced: syncers ask for missing ones, and don't follow those elsewhere |

It also changes the 2026-12-22 principle that apps drive sync with their own policy.

## Costs

- **Events arrive before their parents.** Tickets, chat and agents each have their own code for
  that, and chat's differs: it judges a post by arrival order. I'd write one shared library for
  causal delivery, which most state machines use. It's worth doing whatever becomes of the rest.
- **Holding an event doesn't mean holding its history.** Syncers, verifiers and producers have to
  check, and say "incomplete", not "wrong".
- **A missing parent may be late, or in another ntwk.** The event doesn't say which (question 3).
- **Orphans can stay forever.** Cleaning up is the app's job, but a node can't drop an event today,
  and peers would offer it again.
- **Nodes have no keys of their own.** All of a person's nodes sign as `ntwk-me`, so producers can't
  be told apart yet.
- **Comparing catches a bad node, not bad rules.** Producers with the same bug agree.
- **Every change to the rules is a new state machine**, bug fixes too, produced again from the start.
- **Migrating changes every id**, and each author has to sign their events again. Names like
  `t-4878dc` need an alias. I tried the mapping on the 551 ticket events here, without writing any:
  each ticket kept its status and assignee. None were concurrent, so ties weren't tested.

## Questions for Colin

1. **`evt 1`:** type and version both? I'd say yes.
2. **Does the `ntwk` line stay, or is the ntwk derived from history?** You're not convinced either way.
   - *Remove it:* descent from a genesis already says it. A line can contradict the history.
   - *Keep it:* a node may lack the parents, so it needs the ntwk from the event alone. So does sync,
     to route events and keep ntwks private. And with parents crossing ntwks, an event can descend
     from two geneses.
3. **May the body say a parent is elsewhere?** I'd share a line, `cites <event> <ntwk>`. Without it,
   readers can't tell a late parent from one they'll never have.
4. **Must outputs always be written?** An app that holds the input can run the rules in memory, as
   all do now. I'd publish only when someone needs it.
5. **Is it all right that each ntwk holds its own members?** With one ntwk in, chats can't share a
   membership: a team with ten chats adds a person ten times.
6. **Does the sync policy move into the genesis,** and stay fixed for the ntwk's life? I'd say yes.
7. **Migrate tickets and agents, or start again?** I'd migrate: there are few authors, so it's
   feasible now.
