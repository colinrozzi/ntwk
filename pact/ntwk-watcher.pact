// ntwk-watcher: see ntwk-types.pact for the overview

interface ntwk-watcher {
    @package: string = "ntwk:core"

    use ntwk-types.{stored}

    exports {
        // Events the node stored, oldest first, for one watch. A hint, as a seen message is today:
        // the client keeps the last pos it handled, and after a restart watches since it
        on-stored: func(watch-id: string, events: list<stored>) -> result<_, string>
    }
}
