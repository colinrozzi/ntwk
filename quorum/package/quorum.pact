// ntwk-quorum as a package (../src/lib.rs, and ../../docs/proposals/QUORUM.md): an event of a ntwk is final once
// the threshold of the member nodes that its genesis names have accepted it, by the app's rules. It reads the
// members' accepting ntwks from this node, so an app syncs those (`outputs`) wherever it syncs the ntwk, and
// asks what's final as events of them come.
//
// Link it into an actor beside ntwk-client, as ntwk-accepting. It imports nothing from the host, and doesn't
// need ntwk-accepting: that writes what a member accepts. `input` and `rules` are the app's, as it gives them there.

// the nodes that have to agree, by their keys, as a ntwk's genesis names them, and how many of them
record quorum {
    threshold: u32,
    members: list<string>,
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
    // The members and the threshold that a genesis's body names, if any: lines `quorum <k>` and `member <key>`,
    // before its first blank one. An error if that's no quorum: more than half of them have to agree
    ntwk:quorum/rule.named: func(body: list<u8>) -> result<option<quorum>, string>,
    // the members' accepting ntwks, in the order the genesis names them. An error if it isn't here, or names none
    ntwk:quorum/rule.outputs: func(input: string, rules: string) -> result<list<string>, string>,
    // the events that are final and weren't answered yet: all of them, the first time. It needs no key
    ntwk:quorum/rule.final: func(input: string, rules: string) -> result<list<string>, string>,
    // Write the consensus ntwk: this node's accept of each final event, once, whose parents are the member accepts
    // that make it final. Only what the node lacks is written, and what couldn't be is with the next call. Answers
    // the output's id
    ntwk:quorum/rule.write: func(input: string, rules: string) -> result<string, string>,
}
