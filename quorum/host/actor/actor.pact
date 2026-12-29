// For the tests in ../tests: ntwk-client, ntwk-accepting and ntwk-quorum linked behind one actor, as an app has
// them. A composed actor shows only its entry's exports, so this passes calls on, by their names

// ntwk-accepting's
record accepted {
    event: string,
    follows: list<string>,
}

// ntwk-quorum's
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
    ntwk:accepting/output {
        accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
        id: func(input: string, rules: string) -> result<string, string>,
        accepted: func(input: string, rules: string) -> result<list<string>, string>,
    }
    ntwk:quorum/rule {
        named: func(body: list<u8>) -> result<option<quorum>, string>,
        outputs: func(input: string, rules: string) -> result<list<string>, string>,
        final: func(input: string, rules: string) -> result<list<string>, string>,
        write: func(input: string, rules: string) -> result<string, string>,
    }
}

exports {
    test:actor/all.call: func(function: string, args: value) -> value,
}
