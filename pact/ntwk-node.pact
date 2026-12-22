// ntwk-node: see ntwk-types.pact for the overview

interface ntwk-node {
    @package: string = "ntwk:core"

    use ntwk-types.{event-id, sm-id, pos, signed-event, event-core, page, admit-error, node-error, admitted}

    exports {
        // Check an event (its text parses, its signature is its author's over its id) and store
        // it. Nothing else: its parents needn't be held, and who may write is the readers' to
        // judge. A genesis (no sm) makes a new state machine; the caller is granted it.
        admit: func(event: signed-event) -> result<admitted, admit-error>

        // The events, by id, in the order asked; none for one the node doesn't hold (or the caller
        // may not read)
        get: func(ids: list<event-id>) -> result<list<option<signed-event>>, node-error>

        // Which of these the node holds, in the order asked
        has: func(ids: list<event-id>) -> result<list<bool>, node-error>

        // The events the node holds in a state machine, in the order it stored them, after a
        // position (none: from the start), at most limit (the node may give fewer)
        list: func(sm: sm-id, after: option<pos>, limit: u32) -> result<page, node-error>

        // From now on, call the caller's ntwk-watcher.on-stored for each event stored in these
        // state machines (none: every one the caller may read). With since, first every one stored
        // after that position, so a client that restarts misses nothing. Answers the watch's id
        watch: func(sms: option<list<sm-id>>, since: option<pos>) -> result<string, node-error>

        // Stop a watch
        unwatch: func(watch-id: string) -> result<_, node-error>

        // The newest position: a client starting from scratch lists up to here, then watches
        // since it
        head: func() -> pos
    }
}
