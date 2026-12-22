// ntwk's default syncer, as one actor: the interface a host and apps call, and what it imports.

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/tcp {
        connect: func(address: string) -> result<string, string>,
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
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
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // once: the node to sync, and where to listen for peers. Answers this syncer's key
    ntwk:sync/syncer.setup: func(node: string, listen: string) -> result<string, string>,
    // a peer to stay connected to, as host:port
    ntwk:sync/syncer.add-peer: func(address: string) -> result<_, string>,
    // sync a state machine with the nodes of these keys, and with my own nodes
    ntwk:sync/syncer.sync: func(sm: string, keys: list<string>) -> result<_, string>,
    // sync every state machine with my own nodes, taking up any they have
    ntwk:sync/syncer.everything: func(on: bool) -> result<_, string>,
    // connect to the peers it isn't connected to: the host calls it every few seconds
    ntwk:sync/syncer.tick: func() -> result<_, string>,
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
