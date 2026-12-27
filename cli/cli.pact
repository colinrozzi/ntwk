// The cli app: what the ntwk host calls for each terminal command, and the host interfaces it uses.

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
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        write-file: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,
    // the node this app talks to, once, after init
    ntwk:cli/cli.setup: func(node: string) -> result<_, string>,
    // one terminal command: its words, the text to print
    ntwk:cli/cli.run: func(args: list<string>) -> result<string, string>,
    // follow a state machine: the node tells `sink` (an actor id) when it has news of it, from
    // the first event; answers the watch's id, to ask the node's `news` of
    ntwk:cli/cli.follow: func(sm: string, sink: string) -> result<string, string>,
    ntwk:cli/cli.unfollow: func(watch-id: string) -> result<_, string>,
    // the events by id, as lines to print
    ntwk:cli/cli.render: func(ids: list<string>) -> result<string, string>,
}
