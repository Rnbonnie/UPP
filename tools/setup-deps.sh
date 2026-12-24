#!/usr/bin/env bash
# Prepare the path dependencies used by Cargo.toml without changing an existing checkout.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
dest="$(dirname -- "$root")/furry_femboy"
revision=56a8ed30cdc462e36ddc7320ea57d51863a1fac1

if [[ ! -e "$dest" && ! -L "$dest" ]]; then
    git clone --single-branch --branch v2-arch --no-checkout \
        https://git.tatar/marwy/furry_femboy.git "$dest"
    git -C "$dest" checkout --detach "$revision"
fi

if [[ ! -x "$dest/linux/scripts/nix-run.sh" || ! -f "$dest/linux/crates/tux-cli/src/loader_ctx.rs" ]]; then
    echo "Missing build dependencies in $dest. Existing files were left untouched." >&2
    exit 1
fi
if [[ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" != "$revision" ]]; then
    echo "Using existing dependencies at $dest. Tested revision: $revision" >&2
fi
