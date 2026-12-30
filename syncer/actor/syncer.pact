// ntwk's default syncer: an entry composed with the ntwk-sync and ntwk-client packages
// (tools/compose.py). The interface a host calls, the protocol and node it uses, and the
// ntwk:sync/app it gives the protocol.

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

// theater:simple/runtime's
variant spawn-failure {
    bad-manifest(string),
    wasm-fetch(string),
    handler-registry(string),
    wasm-invalid(string),
    interface-mismatch(string),
    missing-interface(string),
    missing-metadata(string),
    init-failed(string),
    child-panicked(string),
    child-stopped(string),
    timeout(string),
    internal(string),
}

variant runtime-error {
    permission-denied(string),
    runtime-unavailable,
    actor-not-found(string),
    invalid-argument(string),
    spawn-failed(spawn-failure),
    internal(string),
}

// ntwk-sync's (sync/package/sync.pact)
record send {
    conn: string,
    data: list<u8>,
}

record close {
    conn: string,
    why: string,
}

record out {
    send: list<send>,
    close: list<close>,
}

record peer {
    conn: string,
    key: option<string>,
    initiator: bool,
    scopes: list<string>,
}

record stored-event {
    id: string,
    scopes: list<string>,
}

record fingerprint {
    sum: string,
    count: u64,
}

record event-file {
    id: string,
    file: list<u8>,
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

record stored {
    pos: u64,
    id: string,
    sm: string,
    author: string,
    parents: list<string>,
}

record notification {
    watch: string,
    stored: list<stored>,
}

record node-key {
    name: string,
    key: string,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/tcp {
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        set-write-timeout: func(timeout-ms: u64) -> result<_, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
        send: func(actor-id: string, msg: list<u8>) -> result<_, string>,
    }
    theater:simple/runtime {
        spawn: func(manifest: string, init-state: option<value>, wasm-bytes: option<list<u8>>) -> result<string, runtime-error>,
    }
    ntwk:sync/protocol {
        open: func(conn: string, initiator: bool) -> out,
        closed: func(conn: string) -> bool,
        receive: func(conn: string, data: list<u8>) -> out,
        stored: func(events: list<stored-event>) -> out,
        refresh: func() -> out,
        peers: func() -> list<peer>,
    }
    ntwk:sync/identity {
        vouch: func(file: list<u8>) -> result<_, string>,
    }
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
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    ntwk:sync/app.key: func() -> string,
    ntwk:sync/app.sign: func(data: list<u8>) -> result<list<u8>, string>,
    ntwk:sync/app.nonce: func() -> string,
    ntwk:sync/app.knows: func(key: string) -> bool,
    ntwk:sync/app.offer: func(key: string) -> list<string>,
    ntwk:sync/app.take-up: func(key: string, scope: string) -> bool,
    ntwk:sync/app.ids: func(scope: string, prefix: string) -> list<string>,
    ntwk:sync/app.fingerprints: func(scope: string, prefixes: list<string>) -> list<fingerprint>,
    ntwk:sync/app.in-scopes: func(scopes: list<string>, ids: list<string>) -> list<string>,
    ntwk:sync/app.scopes-of: func(text: list<u8>) -> list<string>,
    ntwk:sync/app.get: func(ids: list<string>) -> list<event-file>,
    ntwk:sync/app.admit: func(file: list<u8>) -> result<string, string>,

    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // once: the node to sync, and where to listen for peers. Answers whose node it is, by the
    // person's key (64 hex): what someone else names to sync with it
    ntwk:sync/syncer.setup: func(node: string, listen: string) -> result<string, string>,
    // a peer to stay connected to, as host:port. It answers before it's connected
    ntwk:sync/syncer.add-peer: func(address: string) -> result<_, string>,
    // sync a state machine with the nodes of these keys, and with my own nodes
    ntwk:sync/syncer.sync: func(sm: string, keys: list<string>) -> result<_, string>,
    // sync every state machine with my own nodes, taking up any they have
    ntwk:sync/syncer.everything: func(on: bool) -> result<_, string>,
    // have the peers it isn't connected to connected to: the host calls it every few seconds
    ntwk:sync/syncer.tick: func() -> result<_, string>,
    // for a peer's dialer (dialer/dialer.pact): the connection it made and gave this, or why not
    ntwk:sync/dialing.dialed: func(address: string, conn: result<string, string>) -> result<_, string>,
    // a line per peer
    ntwk:sync/syncer.status: func() -> result<string, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
