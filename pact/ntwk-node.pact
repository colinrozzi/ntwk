// ntwk-node: see ntwk-types.pact for the overview

interface ntwk-node {
    @package: string = "ntwk:core"

    use ntwk-types.{event-id, ntwk-id, pos, signed-event, event-core, page, admit-error, node-error, admitted, node-key}

    exports {
        // Check what an event alone shows (its text is an event's one encoding, its signature is
        // its author's over `evt-sig <id>`) and store it. Nothing else: its parents and its genesis
        // needn't be held, the ntwk it names isn't checked to be true, and who may write is the
        // readers' to judge. A genesis (no ntwk line) makes a new ntwk; the caller is granted it.
        admit: func(event: signed-event) -> result<admitted, admit-error>

        // The events, by id, in the order asked; none for one the node doesn't hold (or the caller
        // may not read)
        get: func(ids: list<event-id>) -> result<list<option<signed-event>>, node-error>

        // Which of these the node holds, in the order asked
        has: func(ids: list<event-id>) -> result<list<bool>, node-error>

        // The events the node holds in a ntwk, in the order it stored them, after a
        // position (none: from the start), at most limit (the node may give fewer)
        list: func(ntwk: ntwk-id, after: option<pos>, limit: u32) -> result<page, node-error>

        // From now on, send the watcher (an actor id) a message for each event stored in these
        // ntwks (none: every one the caller may read). With since, first every one stored
        // after that position, so a client that restarts misses nothing. Answers the watch's id.
        //
        // A message, not a call back: a watcher that admits while the node calls it would wait on
        // the node as the node waits on it. The message is text, a header line, then a line per
        // event, oldest first, at most 64 to a message:
        //   ntwk-stored <watch-id>
        //   <pos> <id> <ntwk|-> <author> <parent,...|->
        // A notification is a hint: the watcher keeps the last pos it handled, and after a
        // restart watches since it
        watch: func(watcher: string, ntwks: option<list<ntwk-id>>, since: option<pos>) -> result<string, node-error>

        // Stop a watch
        unwatch: func(watch-id: string) -> result<_, node-error>

        // The newest position: a client starting from scratch lists up to here, then watches
        // since it
        head: func() -> pos

        // The node's own key (docs/NODE-KEYS.md): what a producer beside it signs its output with,
        // through the keys handler, by this name. Failed if it has none, saying why. The node
        // itself never signs
        key: func() -> result<node-key, node-error>
    }
}
