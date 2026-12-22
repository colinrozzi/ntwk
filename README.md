# ntwk

A network of signed events, grouped into state machines, and the node that keeps them.

The core is small on purpose. A **node** is a store: it checks an event's signature and id, keeps
it, and tells its clients each time it stores one. Everything else is outside it:

- **apps** read the events and compute the state themselves;
- **syncers** (a role an app takes on, or the default syncer) move a state machine's events between
  machines, each by the method the state machine's genesis names.

An event's core is `author`, `sm` (the state machine it belongs to, named by its genesis's id) and
`parent`s; everything else is in its body. Order comes from ancestry alone, never arrival.

ntwk is the next shape of colinrozzi/field and field-node, which keep running the network meanwhile.
Nothing here is built yet.

## Layout

```
docs/CORE.md        the design draft: the core, a chat worked through, sync, open questions
pact/               the node's interface: ntwk-types, ntwk-node, ntwk-watcher
tools/recon-sim.py  a simulation of the default syncer's set reconciliation (docs/CORE.md 5.4)
```

Check the interface with pack's `pact` (colinrozzi/pack): `pact check-dir pact/`.
