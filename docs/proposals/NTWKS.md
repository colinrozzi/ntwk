# The core event (proposal)

The format of an event in a ntwk, and why it is that way. For Colin to mark up (ticket
t-4878dc0f06ad). Nothing here is built. It would replace the event in [CORE.md](../CORE.md) 3.1, and
make its genesis (3.2) a ntwk's, not a state machine's.

A **ntwk** is a signed, content-addressed network of events. Each event is in one ntwk.

## The format

```
evt 1                 what it is, and its format's version
ntwk <id>             the ntwk it's in (absent on a genesis)
author <key>
parent <id>           one or more, in any ntwk (none on a genesis)
body <len>
<len bytes>
```

One event has exactly one encoding, and a node refuses any other:

- An id is `sha256:` and 64 lowercase hex. A key is `ed25519:` and 64 lowercase hex.
- The lines come in this order, with one space after the word and one LF at the end.
- Parents are sorted by their bytes, with none twice.
- The length is decimal, with no leading zeros. The body is raw bytes, and the text ends with it.

The **id** is the hash of the whole text. The **signature** is outside the text: the author's, over
the id as written.

## What a node checks

Only what the event alone shows:

- it's well formed, as above;
- its id is the hash of its bytes;
- its signature is its author's, over that id.

It doesn't need to hold the parents, or the genesis. Whether parents exist, depth, order and heads
are the reader's job, because what counts as complete is something only the application knows.

A node refuses a version or an algorithm it doesn't know as unknown, not as malformed.

## The genesis

A ntwk's first event has no `ntwk` line and no parents. Its id is the ntwk's id. It can't name its
own ntwk, since its id is the hash of its text. Whatever the ntwk needs to say about itself goes in
the genesis's body.

## Why each line

**`evt`** says what kind of object this is. Git does the same: it hashes each object with its type,
so a commit can't be read as a file. We sign the hash, so it matters more here: a signature on an
event can't pass for one on something else. Other signed objects can get their own word later.

**`1`** is the version. Git's objects have none, because its readers skip lines they don't know. Ours
refuse them, to keep one encoding, so they need a way to tell "newer than me" from "broken". IP's
version field does that. It also shows the limit: it makes refusing clean, not migrating easy. The
`1` should almost never change, because the parts likely to change are elsewhere: algorithms are
named in ids and keys, and the rest is in the body.

**`ntwk`** says where the event belongs, from the event alone, so a node can file it without its
history. It's a routing claim: the author signs it, but a node doesn't check that it's true. A
state machine may, by ancestry, and reject an event that doesn't descend from the genesis it names.

**`author`** is the key that signed. It's inside the text, so the id covers it: the same words from
two authors are two events. The key names its algorithm, so a new kind of key needs no new version.

**`parent`** says what the event follows. Order comes from this alone, not from clocks or arrival.
The id covers the parents' ids, so nobody can change an event's history without changing its id.
Parents are sorted because they're a set: otherwise one event could have several ids. They can be in
any ntwk, so an event can name what it was derived from, wherever that is. The line doesn't say which
ntwk, so a reader that doesn't hold a parent can't tell from the line whether it's late or elsewhere.

**`body`** holds everything else, and anything that could change. The node never reads it, so apps
can change what's in it without changing nodes. It's raw bytes with a length, so it needs no
escaping, and a cut-off event is noticed.

**Names on ids and keys**, as Theater's store refs have, let algorithms change without a version.
They cost 7 or 8 bytes each.

## Questions for Colin

1. **`evt 1`:** type and version both? I'd say yes.
2. **Does the `ntwk` line stay, or is the ntwk derived from history?** Not settled.
   - *Remove it:* descent from a genesis already says it, and a line can contradict the history.
   - *Keep it:* a node may lack the parents, so it needs the ntwk from the event alone. So does
     sync, to route events and keep ntwks private. And with parents crossing ntwks, an event can
     descend from two geneses.
3. **Must every event but a genesis have a parent?** I've written it that way: an author who has
   seen nothing else has seen the genesis. A node can check it from the event alone.
