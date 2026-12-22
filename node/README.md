# node

ntwk's node (docs/CORE.md 3.8), a Theater actor in Rust. It checks an event (it parses as
`ntwk 1`, its id is the sha256 of its text, its author signed that id) and stores it, and tells its
watchers. It reads an event's core, never its body.

```
src/lib.rs     the actor: admit, get, has, list, watch, unwatch, head
node.pact      its types and exports, and the host interfaces it imports
host/          tests that run it on a real Theater runtime
```

It needs the `self`, `filesystem` (read and write) and `message-server` handlers. Under its
filesystem root it keeps `events/<id>` (the 64-byte signature, then the text) and `log` (a line per
stored event, in order), and reads the log back when it starts.

## Build and test

On macOS, where Theater's dev shell doesn't build today, nixpkgs' Rust does:

```sh
nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#lld -c \
  cargo build --release --target wasm32-unknown-unknown

cd host && nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#libiconv nixpkgs#pkg-config nixpkgs#openssl -c \
  cargo test
```

`host/` takes Theater from `../../theater` (a checkout beside this repo).

## Not yet

- Grants: every caller may do everything (docs/CORE.md 7, question 6).
- A caller outside Theater: the CLI, scripts and other languages need a door (a socket that speaks
  these exports), as field-node has.
- Typed errors reach a host caller as their debug text: Theater's host call path turns an export's
  `err` into a string.
