# A quorum rule

How a ntwk that needs consensus gets it (tickets t-0b8bcf98a076 and t-afb2c798e371). It's a derived ntwk
like any other ([PRINCIPLES.md](../../PRINCIPLES.md), "one kind of derived ntwk, and they stack"). The decision is
Colin's (2026-12-28). What was worked out in building it is marked so.

The first use is named tags in [pack-registry](https://github.com/colinrozzi/pack-registry): `<pack>:latest`,
an event its publisher writes, and moves by writing the next.

## The decision

**A node accepts a tag for a name only if it descends from the tag it accepts for that name now, or it has
none yet. A tag is final once the threshold of the member nodes have accepted it.**

**Why:** order comes from ancestry alone. Colin: "ordering is determined by ancestry, there is no need for a
'behind' to ever exist". So an accept says nothing of rivals. A tag that follows the node's current one is a move,
and one that doesn't isn't accepted.

Say A and B both name `counter:latest`, and neither had seen the other. A node that accepted A doesn't accept B, and
the other way round. Both nodes hold both events: only which one each accepted differs. That choice follows from
no event, so it's the node's word, signed by its key, as its accepts are.

- **Two rivals can't both be final.** The threshold is more than half, so some member would have accepted both, and
  then one descends from the other. So a name's final tags are a line, and the last is what the name means.
- **Final can't be undone.** More accepts only add to the ones there. A rival that comes late finds the members on
  another tag.
- **A split blocks nothing.** Three rivals, each accepted by one of three members: none is final. The next tag
  follows what its writer had seen, so if that's all three, it's a move for every node, and settles it. "The ntwk
  just keeps moving". Until then the name means what it did.

## Members

The app's ntwk names them in its genesis, by their nodes' keys ([NODE-KEYS.md](../NODE-KEYS.md)), with the threshold:

```
quorum 2
member <node's key>
member <node's key>
member <node's key>
```

They're a static list of nodes, not people, for now. A threshold of half or less is refused. The first quorum is
three nodes on one Mac, 2 of 3, to be distributed later.

## The ntwks

1. **The input**: every tag anyone wrote. Every node holds all of it.
2. **Each member's accepting ntwk** ([accepting/](../../accepting/README.md)), as today, without the rivals it didn't accept.
   These sync wherever the input does, as the next layer reads them.
3. **The consensus ntwk**: the quorum rule's accepts. An accept's parents are exactly the member accepts that make
   the threshold, so it proves itself, and any node that has those can compute it. It need sync only to a reader that
   can't.

Two nodes may have got a different two of three first, so consensus ntwks are compared by the events they accept,
not by id.

The consensus ntwk's genesis is an accepting one, with `rules quorum 1 of <the app's rules>`. Each of its accepts
names the event, but doesn't have it as a parent, which tells the two kinds apart:

```
evt 1
ntwk <that genesis>
author <the node's key>
parent <a member's accept>       as many as the threshold, and nothing else
body <len>
kind accept
event <the event it accepts>
```

Members run the same version of the app's rules: another version's output is another ntwk, and isn't counted.

## The library

`quorum/` is the rule, a library beside the core as `accepting/` is. `src/` is a crate that does no I/O, and `package/`
is `ntwk-quorum.wasm`, which goes in an actor beside ntwk-client:

```
ntwk:quorum/rule.named(body)               the members and the threshold a genesis names
ntwk:quorum/rule.outputs(input, rules)     the members' accepting ntwks: sync these with the input
ntwk:quorum/rule.final(input, rules)       what's final and wasn't answered yet
ntwk:quorum/rule.write(input, rules)       write the consensus ntwk; answers its id
```

Which of two rivals to accept is the app's rules' to say, with `ntwk:accepting/output.accepted`.

## What it costs

- **Enough members must be up.** With 3 and a threshold of 2, one can be away.
- **A node mustn't forget what it accepted.** It reads its own accepts from its store before it accepts another
  tag (worked out in building). One that lost its store mustn't go on with the same key.
- **Lying members.** One that accepts two rivals can make both final. 3 members and a threshold of 2 stand no liar.
  If f of n lie, a threshold k holds as long as 2k > n + f. The two accepts are signed, and show who did it.

## Not yet

- **Changing members.** The genesis fixes them, so a node that's lost for good is a member gone until there's a new
  ntwk. This is the next thing to design.
- **Members that are people**, however many nodes each has.
