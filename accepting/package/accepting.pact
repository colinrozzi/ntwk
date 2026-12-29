// ntwk-accepting as a package (../README.md): writes what a state machine accepts of a ntwk, in an accepting
// ntwk of this node's own, signed with the node's key. Link it into an actor beside ntwk-client, which it reads
// and writes the node through: the actor tells that one its node (ntwk:client/node.use), and its keys handler
// must grant the node's key (docs/NODE-KEYS.md). It imports nothing from the host.

// an event a state machine accepts, and the accepted events it follows: its parents, or, for one that was
// rejected, that one's nearest ancestors that weren't
record accepted {
    event: string,
    follows: list<string>,
}

// ntwk-client's (client/client.pact)
record event {
    id: string,
    author: string,
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

record event-file {
    id: string,
    file: list<u8>,
}

record node-key {
    name: string,
    key: string,
}

record listed {
    ids: list<string>,
    last: u64,
    more: bool,
}

imports {
    // ntwk-client's, whole (an import names a whole interface: client/client.pact)
    ntwk:client/node {
        use: func(node: string) -> result<_, string>,
        key: func(name: string) -> result<string, string>,
        publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
        admit: func(file: list<u8>) -> result<string, string>,
        files: func(ids: list<string>) -> result<list<event-file>, string>,
        events: func(ids: list<string>) -> result<list<event>, string>,
        watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
        unwatch: func(watch: string) -> result<_, string>,
    }
    ntwk:client/identity {
        node-key: func() -> result<node-key, string>,
        vouch: func(person: string) -> result<list<u8>, string>,
    }
    ntwk:client/store {
        has: func(ids: list<string>) -> result<list<bool>, string>,
        list: func(ntwk: string, after: u64) -> result<listed, string>,
    }
}

exports {
    // Write what's accepted of a ntwk. `input` is the ntwk, `rules` the rules' name and version: the output is by
    // those and the node's key. The events are in an order that has each after the ones it follows; one accepted
    // already is passed over. Only what the node lacks is written, so after a restart an app gives them all
    // again. What couldn't be written is, with the next call. Answers the output's id
    ntwk:accepting/output.accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
    // that id, with nothing written
    ntwk:accepting/output.id: func(input: string, rules: string) -> result<string, string>,
    // The events this node has accepted, as its store has it. Rules whose choice depends on what came first, as
    // which of two rivals to accept, ask this before they choose: what they chose before can't be worked out again
    ntwk:accepting/output.accepted: func(input: string, rules: string) -> result<list<string>, string>,
}
