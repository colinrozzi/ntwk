# Encrypted sync

How two nodes sync over plain TCP with nobody between them reading or changing it, and how a node refuses one it
wasn't told of (ticket t-2197322db3b6). Step 1 of [Rolling out](#rolling-out) is built: a node speaks both. Colin,
2027-01-01:

> maybe we have our nodes encrypt their traffic with a private key, and we populate public keys on our different nodes

> I think our ntwks should just operate off tcp connections

The rest was proposed here, and Colin read it, the same day: "great! I like it, go for it".

## The decision

**Each connection makes throwaway keys and encrypts with them. Inside that, each side proves the node key it already
has by signing that connection. A node talks only to keys named in its peers folder.** It's done in `ntwk-sync`, in
the guest, with no change to Theater.

**Why:** a node has an ed25519 key, people vouch for it, and it's what you'd name in a peer file. Signing is the one
thing an actor can do with it. So no new key is needed, and the signature also closes a hole we have now.

**In plain,** each side signs a nonce the other sent, and everything is readable. That signature doesn't say which
connection it's for, so someone in the middle can pass both sides' proofs along and be taken for either
(`sync/src/lib.rs`). Between machines we rely on ssh tunnels. And git, packs and store nodes sync with any key at all:
"Whoever can reach a node can read all it has" (git-ntwk's README).

## The handshake

Noise's `NN` pattern, then the hello and auth we have, now encrypted:

```
connects                                accepts
  e                          ->                          a throwaway key
                             <-         e, ee            another; from here all is encrypted
                             <-         hello, auth      its node key and vouch, and its signature
  hello, auth                ->                          only if that was the key expected
  subscribe, range, ...      <->
```

- **`auth` signs** `ntwk-sync 2 <connects|accepts> <handshake hash>`. The hash covers both throwaway keys, so the signature
  is good for this connection only. Noise's spec describes this use (11.2, channel binding).
- **The side that connects speaks second**, so it shows who it is only to the node it meant to reach.
- **Until both auths check out, nothing else is taken.** `NN` alone proves nobody: the signatures are what do.
- The suite is `Noise_NN_25519_ChaChaPoly_SHA256`, from the `snow` crate. Frames are cut to fit Noise's 65,535-byte
  messages. What each side says it takes (`want +<bytes>`) goes on counting bytes before encryption.

**Why not `XX` or `IK`,** the usual two? Both prove a long-lived X25519 key through Diffie-Hellman. We'd need such a key,
and a Theater change to use it without the actor seeing it: the keys handler signs, seals and opens, but has no
Diffie-Hellman call. `IK` also needs the other's key before the first message, which can be replayed, and saves us
little on connections that stay up for days.

## Which key

**The node's ed25519 key, only to sign.** Nothing is derived from it, and there's no second key to keep.

- **Deriving X25519 from it** works, but Noise's spec says a static key "should not be used outside of Noise", and ours signs
  events. libsodium, which has the conversion, still recommends separate keys.
- **A second key, signed by the first,** is the well-trodden choice: it's what libp2p does, with `XX`. But the signature there is
  over the second key, not the connection, so whoever gets that key passes as the node from then on. An actor's
  randomness is recorded on its chain, so a key it made could be read there. Signing the connection avoids that, and then
  the second key adds nothing.

**The apps have to change for this.** git, packs and store nodes prove themselves with `ntwk-me`, the person's key, which is the
same on all of a person's machines. They'd prove their node's key and show the vouch, as the default syncer does. Their
policy still gets the person's key.

## Peer files

A file in the peers folder gets the key after the address:

```
127.0.0.1:7904 ed25519:<64 hex>       connect there, and expect this key
ed25519:<64 hex>                      this node may connect here
```

- **The second form** is for the side that's connected to, as only one side needs an address. So each machine has a file
  for the other: "we populate public keys on our different nodes".
- **Nodes on one machine** do it themselves: each writes its own key in its `.held` entry, so they find each other with no setup,
  as now.
- **`ntwk key` prints the line to paste**: the node's key, which is the second form as it is, and goes after the address
  in the first.
- **A line that can't be read** connects to nobody, and the node says so. An address that any line gives a key is never
  spoken to in plain.
- **Later** the keys can come from a ntwk of machines: events that say which node keys are ours. It would fill the same
  list, so the handshake doesn't change.

## Refusing

- **Connecting:** if the key isn't the one the file names, hang up before saying who we are, and log both keys.
- **Accepting:** if the key isn't in the folder, hang up. A vouch isn't enough: vouches can't be withdrawn yet, so a stolen
  machine would stay welcome everywhere. Taking its line out is how you shut it out.
- **Removing a line works at once,** closing what's open: the whole folder is read every 2 s, and what's gone from it is
  a peer no more.
- **The app's policy comes after, unchanged:** the folder says which nodes may connect, `knows` and `offer` say what they get.

This ends "whoever can reach a node can read it". To follow someone else's ntwk, they have to list your node.

## Where the crypto runs

**In the guest,** in `ntwk-sync`, which still does no I/O: bytes in, bytes out, tested without a runtime.

The cost is that the throwaway keys come from Theater's `random`, so they're on the actor's chain, and whoever has the
chain could decrypt a recording of that connection. But the chain already has what was said: every event received and sent
crosses it. The node's key never does.

**A Theater handler** would keep the throwaway keys off the chain and run as native code. It's a Theater change for Colin to
read, and every host would need it. Theater's TLS doesn't do as it is: it pins one certificate per actor, not per peer, and the
side that connects can't show one.

**Measured,** two nodes on one busy desktop (Ryzen 5900X), each node and syncer an actor, over loopback
(`syncer/tests/speed.rs`, 2027-01-01):

| | plain | encrypted |
|---|---|---|
| handshake, from connected to both keys proved | 1.0 to 1.3 ms | 1.4 to 1.8 ms |
| 32 events of 900 KB, to a fresh node | 6.8 to 8.7 MB/s | 6.0 to 6.8 MB/s |
| 1000 events of 300 bytes, to a fresh node | 950 to 1130 a second | 890 to 1020 a second |

So big events take 15 to 30% longer, and small ones about 10%. Most of the time goes elsewhere: checking, storing, and
crossing between actors. Compiling the ciphers for speed, not size, made no difference that showed.

## What changes in the code

- **`ntwk-sync`**: the handshake, and the list of keys allowed. It asks the app for 32 random bytes, a new call.
- **`ntwk-peers`**: reads the key after the address, and answers with the decrypted frames that aren't the protocol's
  (`frames`, in what each call did). The packs and store cores pick their own frames (`ask`, `bytes`) out of the raw
  bytes, which won't be readable.
- **Every app** is built again, as both interfaces change.

## Rolling out

1. **One release speaks both.** A file with a key: encrypted, or not at all, so nobody in the middle can talk it down to
   plain. A file without one: plain, as now. The side that accepts waits for the first bytes, and answers in kind.
   Encrypted connections must be from a listed key; plain ones are let in as today.
2. **Update each machine, then add the keys.** An older ntwk reads the whole file as an address, so add a key only once
   everything reading that folder is new. For the same reason, `.held` entries get theirs in the next release.
3. **The next release drops plain.** A file without a key is an error that says so. Only now are unknown nodes kept out.

## What it doesn't cover

- **What's on disk:** events and bytes are kept as they are.
- **Who talks to whom,** when, and how much. Anyone who can connect also learns the key and vouch of the node that answers.
- **A listed node that's gone bad:** it reads all it's offered.
- **A stolen node key,** until its line is removed on every other machine.
- **Flooding** a port that's open to the internet.

## Not decided

- **Whether to publish to strangers.** An `any` line could let every key in, still encrypted, for a ntwk meant to be read by all.
- **An app on the same machine putting bytes in the store.** It connects to the store's sync port with no handshake at
  all. It needs a key, or a port of its own, before plain is dropped.
- **Listening beyond loopback:** whether ports open up, and the ssh tunnels go, once plain is dropped.
