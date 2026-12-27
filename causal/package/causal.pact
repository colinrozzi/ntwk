// ntwk-causal as a package (../src/lib.rs says what it does and what it promises): hands an app a
// ntwk's events, each once all its parents in that ntwk have been delivered, in an order every node
// agrees on. It imports nothing: link it into an actor, which gives it the events as its node tells
// of them (ntwk-client's notifications and events have all it needs) and keeps their bodies by id.
//
// It keeps any number of ntwks apart: `ntwk` is which one, by its genesis's id. Ids are compared,
// never read.

record event {
    id: string,
    // the ntwk it's in: for a genesis, its own id. ntwk-client calls it `sm`
    ntwk: string,
    parents: list<string>,
    // the app's rule: which of its parents to wait for. None: every one not known to be in another
    // ntwk. It has to follow from the event alone
    waits-for: option<list<string>>,
}

// where a delivered event is in the order: by depth (the genesis has 0, any other one more than its
// deepest parent), then id
record place {
    depth: u32,
    id: string,
}

record waiting {
    id: string,
    // its parents that aren't delivered: ones that aren't here, and ones that wait themselves
    parents: list<string>,
}

exports {
    // Take events in, in any order, and more than once. Answers the ones that can now be delivered,
    // in order: each is answered once. They may belong before ones delivered already: an app that
    // reads the order computes again from the first of them. Events of other ntwks are only noted as
    // being elsewhere, so that none of this one waits for them
    ntwk:causal/delivery.take: func(ntwk: string, events: list<event>) -> list<place>,
    // the delivered events, in order: all, or from this place on, itself included
    ntwk:causal/delivery.delivered: func(ntwk: string, start: option<place>) -> list<place>,
    // the delivered events that no delivered event has as a parent, by id: a new event's parents
    ntwk:causal/delivery.heads: func(ntwk: string) -> list<string>,
    // the events held back, and the parents each waits for
    ntwk:causal/delivery.waiting: func(ntwk: string) -> list<waiting>,
    // the ids waited for that haven't been given: late, or in a ntwk nobody has said. An app that
    // finds one in its node gives it to take, whichever ntwk it's in
    ntwk:causal/delivery.missing: func(ntwk: string) -> list<string>,
}
