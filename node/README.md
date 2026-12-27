# node

ntwk's node (docs/CORE.md 3.8), a Theater actor in Rust. It checks what an event alone
shows ([docs/proposals/NTWKS.md](../docs/proposals/NTWKS.md): its text is an event's one encoding,
and its author signed `evt-sig <id>`, the id being the hash of the text) and stores it, and tells its
watchers: one message when there's news, which they ask for with `news`, not one per event. It
reads an event's core, never its body, and doesn't ask for its parents or its genesis.

It refuses an event as `malformed` (not an event in any version), `unknown` (a version or an
algorithm it doesn't know: a newer node may take it), `bad-signature` or `too-large` (over 1 MiB).

```
src/lib.rs     the actor: admit, get, has, list, watch, news, unwatch, head, key
node.pact      its types and exports, and the host interfaces it imports
host/          tests that run it on a real Theater runtime
../event/      the event: its encoding and every check on it, with their tests
```

It needs the `self`, `filesystem` (read and write), `message-server` and `keys` handlers. Under its
filesystem root it keeps `events/<id>` (the 64-byte signature, then the text), `log` (a line per
stored event, in order), which it reads back when it starts, and `key`, the name of its own key.

It makes that key on its first start, and answers it with `key`
([docs/NODE-KEYS.md](../docs/NODE-KEYS.md)). Its keys grant is `ntwk-node-*`. Without one, or with its
key gone, it still stores, and `key` says why it has none. It won't start on a store from before
`evt 1`: those events can't be carried over, as their authors signed the old ones.

## Build and test

In the repo's dev shell (`nix develop`):

```sh
cargo build --release --target wasm32-unknown-unknown
cd host && cargo test
```

## Not yet

- Grants: every caller may do everything (docs/CORE.md 7, question 6).
- Typed errors reach a host caller as their debug text: Theater's host call path turns an export's
  `err` into a string.
