// ntwk-client: what every app does with its node, as a package to link into an actor. It talks to
// the node over rpc and signs with the actor's keys, so the actor needs the rpc and keys handlers.

// an event (../docs/proposals/NTWKS.md) as an app reads it: the core lines, and the body. An id is
// `sha256:` and 64 hex, an author `ed25519:` and 64 hex
record event {
    id: string,
    author: string,
    // its ntwk: its ntwk line, or its own id if it's a genesis
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

// an event file: the 64-byte signature, then the text
record event-file {
    id: string,
    file: list<u8>,
}

// an event a watch notification tells of: the node stored this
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

// the node's own key: its name, to sign with, and its public half (`ed25519:` and 64 hex)
record node-key {
    name: string,
    key: string,
}

// an event a state machine accepts, and the accepted events it follows: its parents, or, for one that was
// rejected, that one's nearest ancestors that weren't
record accepted {
    event: string,
    follows: list<string>,
}

imports {
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
}

exports {
    // the node to talk to: once, before the rest
    ntwk:client/node.use: func(node: string) -> result<_, string>,
    // a key's public half as events name it (`ed25519:` and 64 hex), made if it isn't yet
    ntwk:client/node.key: func(name: string) -> result<string, string>,
    // write an event, sign it with that key, admit it: answers its id. In a ntwk (sm), with at least
    // one parent; or a genesis, with neither. Parents may be in any order
    ntwk:client/node.publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
    // admit an event file from elsewhere: answers its id
    ntwk:client/node.admit: func(file: list<u8>) -> result<string, string>,
    // the files of the events the node holds, of these ids
    ntwk:client/node.files: func(ids: list<string>) -> result<list<event-file>, string>,
    // the events the node holds, of these ids, read
    ntwk:client/node.events: func(ids: list<string>) -> result<list<event>, string>,
    // tell this actor (by message, for events.notification to read) of the events stored in these
    // ntwks (none: all) after this position (none: from now on). Answers the watch
    ntwk:client/node.watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
    ntwk:client/node.unwatch: func(watch: string) -> result<_, string>,

    // the node's own key (../docs/NODE-KEYS.md): what a state machine's output is signed with, by
    // giving its name to publish. The actor's keys handler must grant that name
    ntwk:client/identity.node-key: func() -> result<node-key, string>,
    // have the person with this key (by its name, as in publish) say this node is theirs: an event,
    // the same one each time, admitted. Answers its file, which sync shows to peers
    ntwk:client/identity.vouch: func(person: string) -> result<list<u8>, string>,

    // Write what a state machine accepts of a ntwk, in an accepting ntwk of this node's own
    // (../docs/ACCEPTING.md), signed with the node's key. `input` is the ntwk, `rules` the rules' name and
    // version: the output is by those and the key. The events are in an order that has each after the
    // ones it follows; one accepted already is passed over. Only what the node lacks is written, so after
    // a restart an app gives them all again. What couldn't be written is, with the next call. Answers
    // the output's id
    ntwk:client/accepting.accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
    // that id, with nothing written
    ntwk:client/accepting.output: func(input: string, rules: string) -> result<string, string>,

    // read an event's text
    ntwk:client/events.read: func(text: list<u8>) -> result<event, string>,
    // read a watch notification: the events it tells of, which this asks the node for. None if the
    // message isn't one. The node sends a watch's next message only once this one is read, so read
    // every message, once, as it comes
    ntwk:client/events.notification: func(message: list<u8>) -> option<notification>,
}
