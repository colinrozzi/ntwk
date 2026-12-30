// A dialer: it connects to one peer for the actor that syncs, which spawned it (manifest.toml).
//
// Ask it with a message, `<asker's actor id> <host:port>`. It connects, gives the asker the connection
// (tcp's transfer), then calls the asker's
//
//     ntwk:sync/dialing.dialed: func(address: string, conn: result<string, string>) -> result<_, string>
//
// with the connection's id, or why there's none. One ask at a time: it's busy until it has said.
// The asker also gets tcp-client.handle-connection-transfer for the connection, before or after that, and has
// nothing to do for it but answer ok (an err closes the connection).

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/lifecycle {
        link: func(subject: string) -> result<_, string>,
    }
    theater:simple/tcp {
        connect: func(address: string) -> result<string, string>,
        transfer-async: func(connection-id: string, target-actor: string) -> result<_, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
