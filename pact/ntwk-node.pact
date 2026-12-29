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

        // From now on, tell the watcher (an actor id) by message when events are stored in these
        // ntwks (none: in any the caller may read). With since, of those stored after that position
        // too, so a client that restarts misses nothing. Answers the watch's id.
        //
        // A message, not a call back: a watcher that admits while the node calls it would wait on
        // the node as the node waits on it. The message is text, one line, and only says there's
        // news, which the watcher then asks for:
        //   ntwk-stored <watch-id>
        // Until it has asked, it isn't sent another: a burst of events, however many, is one message
        // in its mailbox, never one each. A watcher that has ended loses its watch when the node next
        // has news for it: one started in its place watches again, since the last pos it read. So
        // register with the message server before watching
        watch: func(watcher: string, ntwks: option<list<ntwk-id>>, since: option<pos>) -> result<string, node-error>

        // What's stored for a watch after a position (none: from the watch's start), oldest first, at
        // most 64: call it once for each message, with the last pos it answered. If more follow,
        // another message is on its way: no need to call again before it
        news: func(watch-id: string, after: option<pos>) -> result<page, node-error>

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
