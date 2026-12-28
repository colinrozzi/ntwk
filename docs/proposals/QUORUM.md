# A quorum rule

*Proposal, for Colin to agree or change (ticket t-0b8bcf98a076). Nothing here is built.*

A ntwk that needs consensus gets it from a quorum rule over its members' accepted ntwks
([PRINCIPLES.md](../../PRINCIPLES.md), "one kind of derived ntwk, and they stack"). When two events can't
both win, how does the quorum choose one, for good?

## The decision

**When a node accepts an event that competes with others, its accept says which of them the node picked.
A node picks once. An event is final when k members picked it.**

Say A and B both claim spot 3, and neither had seen the other. Both are valid, so every member accepts
both. Which one a member saw first follows from no event, so it can only enter as somebody's signed word.
The member's accept is that word:

```
kind accept                      kind accept
event <A>                        event <B>
contest spot-3 1                 contest spot-3 1
                                 behind <this node's accept of A>
```

- **`contest`** names what is being competed for. The app's rules work it out from the event and its
  ancestors, so all members write the same, and the quorum rule needs to know nothing about spots.
- **`behind`** is on every accept in a contest but the node's first, and names that first one, which is
  also a parent. An accept with no `behind` is the pick.
- A node that gets both at once picks the lower id. That only makes members agree more often. The id never
  decides the winner.

With more than half the members needed and one pick each, two events can't both win. A claim that turns up
late finds the picks already made, so it can't flip anything.

### Why not a full self-parent

The ticket suggests that each accept name its node's previous accept, as in hashgraph. That works too: a
member's pick would be the first accept of the contest in its chain. I'd keep the link inside the contest:

- **A chain makes every accept depend on arrival.** Today a node's output follows from its key, the rules
  and the input, so it can be written again from nothing ([ACCEPTING.md](../ACCEPTING.md)). With a chain
  that's lost for every event. With `behind` it's lost only for contested ones.
- **A shorter proof.** The k picks are enough. With a chain, a reader has to walk each member's back to see
  that nothing came before.
- **Neither stops a lie.** A dishonest member can sign two picks, or two chains. Either way, two signed
  events show it.

A chain has two advantages. Contests needn't be named when accepting, and a node restored from an old copy
gives itself away at its next accept, not only at its next contest.

## The ntwks

**The input's genesis** names the members, the threshold and the app's rules:

```
quorum 2
member <person's key> <node's key>
member <person's key> <node's key>
member <person's key> <node's key>
rules <name and version>
```

The threshold counts people, as two nodes of one person aren't independent. So a person is named once,
with one node, and that node counts only with its person's vouch ([NODE-KEYS.md](../NODE-KEYS.md)). A
threshold of half or less is refused.

**Each member's accepted ntwk** is as today, plus the two lines above on contested events. These sync among
the members, as does the input.

**The consensus ntwk** is the quorum rule's accepts. An accept's parents are exactly the k member accepts
that justify it: picks, if the event is contested. So it proves itself, whoever wrote it. Any node with the
members' accepts can write one. Two nodes may hold different k, so consensus ntwks are compared by the events
they accept, not by id.

Order still comes from parenthood alone: consensus says which events count, not which came first. Members
don't cite each other's accepts, so there are no rounds, virtual votes or witnesses.

## Finality

- **It can't be undone.** More accepts only add to the k that are there.
- **The next contest follows the last.** A claim on spot 3 once it's free names the consensus accept that
  settled contest 1 as a parent, and is in `spot-3 2`. The app's rules refuse it otherwise. So each spot has
  its own line of winners, and nothing orders one spot against another.
- **Final takes a round trip.** An app that acts on a claim (starts an agent, say) waits for k members.

## What it costs

- **Enough members must be up.** With 3 members and a threshold of 2, one can be away. With one person, it's
  a quorum of one: their named node decides, and nothing settles while it's off.
- **A pick must not be lost.** A node reads its own picks from its store before it makes another. If it lost
  the store, it could pick again, so it mustn't go on with the same key.
- **Lying members.** If f members sign two picks, there's still only one winner as long as 2k > n + f: 4
  members and a threshold of 3 stand one liar, 3 and 2 stand none.

## Open questions

1. **`behind`, or the full chain?** I recommend `behind`, for the reasons above.
2. **What if the picks split?** Three claims, three members, one pick each: nobody can win, ever. I recommend
   that the quorum rule write that down too: a `split`, whose parents are the picks that prove it. It settles
   the contest with no winner, and claimants try again in the next. The catch is that this trusts members
   more than the rest does. With even one signing two picks, one reader can hold proof of a split and another
   of a winner. The alternative is that a split stays stuck until a person steps in.
3. **Do we need to stand liars at all?** I recommend not at first: members are people who know each other, two
   picks are proof against their signer, and a higher threshold makes lying harder.
4. **How do members, or the rules, change?** The genesis fixes both. If old and new members could both settle
   a contest, it could have two winners, and new rules mean new accepted ntwks, whose picks start over. I
   recommend starting with neither: a change is a new ntwk that begins from what the old one settled. But then
   a lost laptop is a member gone until there's a new ntwk, so this is the first thing to design next.
5. **Is one node per person right?** It follows from counting people. The cost is that your other nodes can't
   stand in when that one is off.
