# Range-based set reconciliation over event ids (32-byte sha256), ordered by id.
# Fingerprint of a range: sha256(sum of ids mod 2^256 || count)[:16]. Branching B, id-list threshold T.
import hashlib, os, bisect, random, sys
MOD = 1 << 256
def fp(ids): return hashlib.sha256((sum(ids) % MOD).to_bytes(32,'big') + len(ids).to_bytes(8,'big')).digest()[:16]
def rng(s, lo, hi): return s[bisect.bisect_left(s, lo):bisect.bisect_left(s, hi)]

def reconcile(A, B, Bf=16, T=32):
    A, B = sorted(A), sorted(B)
    # each side's message: list of (lo, hi, kind, payload); start: A sends B fingerprints of Bf splits of its whole set
    def split(s, lo, hi):
        items = rng(s, lo, hi)
        if len(items) <= T: return [(lo, hi, 'ids', items)]
        # split at item boundaries into Bf ranges of about equal count
        k = len(items); out = []; prev = lo
        for i in range(1, Bf + 1):
            nxt = hi if i == Bf else items[i * k // Bf]
            if nxt > prev: out.append((prev, nxt, 'fp', fp(rng(s, prev, nxt))))
            prev = nxt
        return out
    msg = [(0, MOD, 'fp', fp(A))]; sender, recv = A, B   # one fingerprint of the whole set first
    rounds = 0; nbytes = 0; a_needs = set(); b_needs = set(); turn = 'A'
    while msg:
        rounds += 1
        nbytes += sum(33 + (16 if k == 'fp' else 32 * len(p) + 4) for lo, hi, k, p in msg)  # bound + mode + payload
        reply = []
        for lo, hi, k, p in msg:
            mine = rng(recv, lo, hi)
            if k == 'fp':
                if fp(mine) != p: reply += split(recv, lo, hi)
            else:  # an id list: the receiver now knows both sides of this range
                theirs = set(p); m = set(mine)
                if turn == 'A': b_needs |= theirs - m; a_needs |= m - theirs
                else: a_needs |= theirs - m; b_needs |= m - theirs
        msg = reply; recv = A if recv is B else B; turn = 'B' if turn == 'A' else 'A'
    return rounds, nbytes, len(a_needs), len(b_needs)

random.seed(1)
def ids(n): return [int.from_bytes(os.urandom(32), 'big') for _ in range(n)]
print(f"{'n':>9} {'diff':>6} {'rounds':>6} {'bytes':>9} {'bytes/diff':>10}  found")
for n in [100, 10_000, 100_000, 1_000_000]:
    common = ids(n)
    for d in [0, 1, 10, 100, 1000]:
        if d > n: continue
        a_only, b_only = ids(d // 2 + d % 2), ids(d // 2)
        r, b, an, bn = reconcile(common + a_only, common + b_only)
        ok = an == len(b_only) and bn == len(a_only)
        print(f"{n:>9} {d:>6} {r:>6} {b:>9} {(b // d if d else 0):>10}  {'ok' if ok else 'MISSED'}")
