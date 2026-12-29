# Accepting ntwks

A state machine that accepts events of a ntwk writes which ones, as a ntwk of its own (tickets
t-adc6a01ef41f and t-59472b; the principle is in [PRINCIPLES.md](../PRINCIPLES.md)).

**Why:** a reader can then see what counts without running the rules, or knowing them. An explorer reads
any app's, as they're all alike.

## The events

The genesis says what it's of:

```
evt 1
author <the node's key>
body <len>
kind accepting
input <the input ntwk's id>
rules <the rules' name and version>
```

Every other event accepts one of the input's:

```
evt 1
ntwk <that genesis>
author <the node's key>
parent <the event it accepts>
parent <the accept of each accepted event that one follows>
body <len>
kind accept
event <the event it accepts>
```

An event follows its parents or, for one that was rejected, that one's nearest ancestors that weren't. If
that's nothing (the input's genesis), the accept follows the output's genesis. So the output has the
shape of the input's valid part.

- **The body names the event** because a parent's line doesn't say which ntwk the parent is in. A reader
  that wants the output in causal order has to know which parent not to wait for, from the event alone.
- **The genesis names the rules**, with a version. Rules that accept something else are other rules: give
  them a new version, and their output is a new ntwk. Under the old name, the output would say what both
  versions accepted.
- **Rejected events aren't mentioned.** One that isn't accepted was rejected, or waits for a parent, or
  hasn't reached this node.

`ntwk_event` reads and writes these (`event/src/accept.rs`).

## Who writes one

**Every node that runs the rules writes its own**, a node that's up for one command too. The rules are
pure, so none of them knows better than another, and choosing one to write for all would need the nodes
to agree on something. And a reader of any node finds the output beside the input.

**It's signed with the node's key**, and the node's person vouches for that key
([NODE-KEYS.md](NODE-KEYS.md)), so a reader can tell whose word it is.

**Two nodes' accepts of one event are two events**, by two authors, in two ntwks. They name the same event
and the same rules, and their parents accept the same events. So outputs are compared by the events they
accept:

- both have an accept of it: the accepts have the same parents, but for whose they are;
- only one has: the other hasn't got the event yet, or one of the two is wrong, and its key says which.

They're never merged, and no accept follows another node's.

**Nothing in it varies**: no time, no nonce. So what a node writes follows from its key, the rules and the
input, in whatever order the input came. Writing it again gives the same events, which the node has. So an
output needs no saved state and no migration: an app works out all of it each time it starts, and writes
what isn't there. That's how a store from before this gets its output, and how one that was cut short is
completed.

**Unless events compete.** Where two can't both win, a node accepts the one it has first, and that follows from
no event ([proposals/QUORUM.md](proposals/QUORUM.md)). So such rules ask what their node accepted before
(`quorum.accepted`) and keep to it, and two nodes' accepts can differ in this: which of two rivals each has, and so
which parents the accepts have that follow them.

**It needn't be synced**, but to a quorum. Every node that has the input and the rules writes the same of it. Sending
it to a reader without the rules is an app's choice, like any sync. A member's of a quorum has to reach whoever works
out what's final.

## For an app

```
accepting.accept(input, rules, events)    from ntwk-client: writes what the node lacks, answers the output's id
accepting.output(input, rules)            that id: an app that watches every ntwk passes over its own output
identity.vouch(person)                    once, at the start
```

The app gives each accepted event, in causal order, with the accepted events it follows. Its keys grant
must cover its node's key (NODE-KEYS.md). A node whose key is gone is still a store, so an app shouldn't stop
for that: it says so, and the output is written when the key is back.

## What a quorum accepted

A ntwk whose genesis names members has a second kind of output, the consensus ntwk
([proposals/QUORUM.md](proposals/QUORUM.md)). It has the same genesis, with `rules quorum 1 of <the app's rules>`, and
an accept for each event that enough members accepted:

```
evt 1
ntwk <that genesis>
author <the node's key>
parent <a member's accept>       as many as the threshold, and nothing else
body <len>
kind accept
event <the event it accepts>
```

The event isn't a parent, which is how a reader tells the two kinds of accept apart. The parents prove it: accepts of
that event, each by a member, in the member's own accepting ntwk. From ntwk-client:

```
quorum.named(body)               the members and the threshold a genesis names
quorum.outputs(input, rules)     the members' accepting ntwks: sync these with the input
quorum.accepted(input, rules)    what this node accepted before: ask before choosing between rivals
quorum.final(input, rules)       what's final and wasn't answered yet
quorum.write(input, rules)       write the consensus ntwk; answers its id
```

Members run the same version of the rules: another version's output is another ntwk, and isn't counted.

## For a reader

A node's output of an input has an id that follows from its key, so a reader that knows the three can ask
for it. Otherwise it's the genesis that reads as `accepting_of` that input. Check that a key you trust, or
one your person vouches for, signed it: anyone can write one.

## The cost

An event for each accepted event, about 450 bytes each, in every node's store.
