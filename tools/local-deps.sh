#!/bin/sh
# Build against the checkouts beside this repo instead of GitHub, to change them together:
#
#   tools/local-deps.sh on      take ntwk's and Theater's crates from ../ntwk and ../theater, whichever
#                               are there (cargo's [patch], in .cargo/config.toml, which git ignores)
#   tools/local-deps.sh off     back to what the Cargo.locks pin
#   tools/local-deps.sh args    while on: the arguments that give nix develop ../ntwk's wasms too
#
# While it's on, cargo writes the Cargo.locks without the patched crates' revisions: don't commit
# them. `off` puts back the committed ones. The same script is in ntwk, ntwk-agents and ntwk-chat.
set -eu
cd "$(dirname "$0")/.."
config=.cargo/config.toml
mark="# Written by tools/local-deps.sh: remove it with tools/local-deps.sh off"

is_on() { [ -f $config ] && [ "$(head -n 1 $config)" = "$mark" ]; }
locks() { git ls-files Cargo.lock '*/Cargo.lock'; }

# The crates the committed Cargo.locks take from a repo of colinrozzi's
crates() {
    for l in $(locks); do git show "HEAD:$l"; done |
        awk -v repo="git+https://github.com/colinrozzi/$1" -F '"' '
            /^name = / { name = $2 }
            /^source = / { split($2, s, "[?#]"); if (s[1] == repo) print name }' | sort -u
}

case "${1:-}" in
on)
    if [ -f $config ] && ! is_on; then
        echo "local-deps: $config is there already, and isn't this script's" >&2; exit 1
    fi
    if ! is_on && ! git diff --quiet HEAD -- $(locks); then
        echo "local-deps: commit the changes to the Cargo.locks first: off puts back the committed ones" >&2; exit 1
    fi
    text=$mark
    for repo in ntwk theater; do
        names=$(crates $repo)
        [ -n "$names" ] || continue
        if [ ! -d ../$repo ]; then
            echo "local-deps: no ../$repo: still from GitHub"; continue
        fi
        text="$text

[patch.\"https://github.com/colinrozzi/$repo\"]"
        for c in $names; do
            for d in ../$repo/crates/$c ../$repo/${c#ntwk-}; do
                [ ! -f $d/Cargo.toml ] || { text="$text
$c = { path = \"$d\" }"; break; }
            done
        done
        echo "local-deps: $repo from ../$repo"
    done
    case "$text" in *patch*) ;; *) echo "local-deps: nothing to patch" >&2; exit 1 ;; esac
    mkdir -p .cargo
    printf '%s\n' "$text" > $config
    ;;
off)
    is_on || { echo "local-deps: already off"; exit 0; }
    rm $config
    rmdir .cargo 2>/dev/null || true
    git checkout -q HEAD -- $(locks)
    echo "local-deps: off"
    ;;
args)
    # git+file, not path: only what git tracks, not target/ and all. Not when $NTWK_LOCAL_WASMS says
    # which wasms to use
    if is_on && [ -z "${NTWK_LOCAL_WASMS:-}" ] && grep -q '^\[patch."https://github.com/colinrozzi/ntwk"\]' $config; then
        echo "--override-input ntwk git+file:$(cd ../ntwk && pwd -P)"
    fi
    ;;
*)
    sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2
    ;;
esac
