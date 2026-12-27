// ntwk-node as this actor implements it: the types of pact/ntwk-types.pact and the exports of
// pact/ntwk-node.pact, in the world form pack_types! reads, with the host interfaces it imports.
// One change from pact/: watch names its watcher, and the node tells it by message, not by rpc
// (a watcher calling admit while the node called it back would deadlock): docs/CORE.md 3.8.

record signed-event {
    sig: list<u8>,
    text: list<u8>,
}

record event-core {
    id: string,
    ntwk: option<string>,
    author: string,
    parents: list<string>,
}

record stored {
    pos: u64,
    core: event-core,
}

record page {
    entries: list<stored>,
    more: bool,
}

record admitted {
    core: event-core,
    new: bool,
    pos: u64,
}

// the node's own key: the keys handler's name for it, and its public half (`ed25519:` and 64 hex)
record node-key {
    name: string,
    key: string,
}

variant admit-error {
    malformed(string),
    bad-signature,
    not-granted(string),
    too-large(u64),
    unknown(string),
}

variant node-error {
    not-granted(string),
    no-such-watch(string),
    failed(string),
}

variant filesystem-error {
    not-found(string),
    permission-denied(string),
    already-exists(string),
    not-a-directory(string),
    is-a-directory(string),
    invalid-path(string),
    io-error(string),
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        write-file: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
        append-file: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
        create-dir: func(path: string) -> result<_, filesystem-error>,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
        send: func(actor-id: string, msg: list<u8>) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,
    ntwk:core/ntwk-node.admit: func(event: signed-event) -> result<admitted, admit-error>,
    ntwk:core/ntwk-node.get: func(ids: list<string>) -> result<list<option<signed-event>>, node-error>,
    ntwk:core/ntwk-node.has: func(ids: list<string>) -> result<list<bool>, node-error>,
    ntwk:core/ntwk-node.list: func(ntwk: string, after: option<u64>, limit: u32) -> result<page, node-error>,
    ntwk:core/ntwk-node.watch: func(watcher: string, ntwks: option<list<string>>, since: option<u64>) -> result<string, node-error>,
    ntwk:core/ntwk-node.news: func(watch-id: string, after: option<u64>) -> result<page, node-error>,
    ntwk:core/ntwk-node.unwatch: func(watch-id: string) -> result<_, node-error>,
    ntwk:core/ntwk-node.head: func() -> u64,
    ntwk:core/ntwk-node.key: func() -> result<node-key, node-error>,
}
