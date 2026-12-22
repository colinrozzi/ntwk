#!/usr/bin/env python3
"""Compose packr packages into one actor: the entry first, then the packages it's made with.

    compose.py -o actor.wasm entry.wasm package.wasm...

Every import a component makes that another one exports (same interface and name) is linked to it;
the rest (host functions) stay imports of the actor, which presents the entry's exports. Needs
`packr` (0.25) and binaryen's `wasm-merge` on PATH.
"""
import json, os, subprocess, sys, tempfile

def leb(b, i):
    n = shift = 0
    while True:
        x = b[i]; i += 1
        n |= (x & 0x7f) << shift; shift += 7
        if x < 0x80:
            return n, i

def wasm_imports(path):
    """The (module, name) of each function a wasm imports: its pact may declare more, unused"""
    b = open(path, "rb").read()
    i, out = 8, set()
    while i < len(b):
        sid = b[i]; size, i = leb(b, i + 1)
        if sid == 2:
            j = i
            count, j = leb(b, j)
            for _ in range(count):
                n, j = leb(b, j); mod = b[j:j + n].decode(); j += n
                n, j = leb(b, j); name = b[j:j + n].decode(); j += n
                kind = b[j]; j += 1
                if kind == 0:
                    _, j = leb(b, j); out.add((mod, name))
                elif kind == 1:
                    j += 1; flags, j = leb(b, j); _, j = leb(b, j)
                    if flags & 1: _, j = leb(b, j)
                elif kind == 2:
                    flags, j = leb(b, j); _, j = leb(b, j)
                    if flags & 1: _, j = leb(b, j)
                elif kind == 3:
                    j += 2
                else:
                    sys.exit(f"compose: {path}: an import of kind {kind}")
            return out
        i += size
    return out

def main():
    args = sys.argv[1:]
    if len(args) < 4 or args[0] != "-o":
        sys.exit(__doc__)
    out, wasms = args[1], [os.path.abspath(w) for w in args[2:]]
    surface = {}
    for w in wasms:
        info = json.loads(subprocess.run(["packr", "inspect", "--json", w], check=True, capture_output=True, text=True).stdout)
        surface[w] = info
    names = {w: os.path.splitext(os.path.basename(w))[0].replace("-", "_") for w in wasms}
    toml = []
    for i, w in enumerate(wasms):
        toml += ["[[component]]", f'name = "{names[w]}"', f'wasm = "{w}"'] + (["entry = true"] if i == 0 else []) + [""]
    links = 0
    for w in wasms:
        used = wasm_imports(w)
        for imp in surface[w]["imports"]:
            if (imp["interface"], imp["name"]) not in used:
                continue
            providers = [p for p in wasms if p != w and any(e["interface"] == imp["interface"] and e["name"] == imp["name"] for e in surface[p]["exports"])]
            if len(providers) > 1:
                sys.exit(f"compose: {imp['interface']}.{imp['name']} is exported by more than one package")
            if providers:
                fn = f'{imp["interface"]}.{imp["name"]}'
                toml += ["[[link]]", f'consumer = "{names[w]}"', f'import = "{fn}"', f'provider = "{names[providers[0]]}"', f'export = "{fn}"', ""]
                links += 1
    with tempfile.TemporaryDirectory() as d:
        manifest = os.path.join(d, "compose.toml")
        open(manifest, "w").write("\n".join(toml))
        subprocess.run(["packr", "compose", manifest, "-o", os.path.abspath(out)], check=True, stdout=subprocess.DEVNULL)
    print(f"composed {out}: {len(wasms)} packages, {links} links")

main()
