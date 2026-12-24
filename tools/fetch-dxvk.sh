#!/usr/bin/env bash
# Download pinned Windows builds of DXVK (d3d11/dxgi, zlib license) and vkd3d-proton
# (d3d12, LGPL-2.1) for UPP. Only the x64 DLLs are kept. Nothing is placed in the repo.
#   tools/fetch-dxvk.sh            # both
#   tools/fetch-dxvk.sh dxvk       # only DXVK
# Install location: ${XDG_CACHE_HOME:-~/.cache}/upp/{dxvk,vkd3d-proton}/x64, which
# upp-host searches after the package folder (override with UPP_DXVK_DIR / UPP_VKD3D_DIR;
# UPP_D3D12=0 hides d3d12.dll, UPP_D3D=0 hides both).
set -euo pipefail

DXVK_VERSION=3.2.1
DXVK_SHA256=18798917339c189a6b310f7f72a52fb85bbffc3b2c947b7934b5d271e522405c
VKD3D_VERSION=3.2
VKD3D_SHA256=48c7bec7ce0846d045d97998a66a9d1a34bc7643ef6dae75a3cb81e810d08d9b

cache="${XDG_CACHE_HOME:-$HOME/.cache}/upp"
mkdir -p "$cache"

# fetch NAME VERSION URL SHA256 TAR_DECOMPRESS_FLAG DLL...
fetch() {
    local name=$1 version=$2 url=$3 sum=$4 flag=$5
    shift 5
    local dest="$cache/$name-$version"
    if [[ -f "$dest/.complete" ]]; then
        echo "$name $version already installed in $dest"
    else
        # Each archive goes into its own new, empty directory.
        local work
        work=$(mktemp -d "$cache/.$name-XXXXXX")
        trap 'rm -rf "$work"' RETURN
        local archive="$work/archive/${url##*/}"
        mkdir "$work/archive" "$work/extract"
        echo "Downloading $url"
        curl -fsSL --proto '=https' --retry 3 -o "$archive" "$url"
        echo "$sum  $archive" | sha256sum -c --quiet -
        local members=()
        for dll in "$@"; do members+=("$name-$version/x64/$dll"); done
        tar -x "$flag" -f "$archive" -C "$work/extract" --no-same-owner --no-same-permissions \
            "${members[@]}"
        rm -rf "$dest"
        mkdir -p "$dest/x64"
        for dll in "$@"; do
            local f="$work/extract/$name-$version/x64/$dll"
            [[ -f "$f" && ! -L "$f" ]] || { echo "missing $dll in archive" >&2; return 1; }
            install -m 0644 "$f" "$dest/x64/$dll"
        done
        touch "$dest/.complete"
        echo "Installed $name $version into $dest"
    fi
    ln -sfn "$name-$version" "$cache/$name"
}

want=${1:-all}
if [[ $want == all || $want == dxvk ]]; then
    fetch dxvk "$DXVK_VERSION" \
        "https://github.com/doitsujin/dxvk/releases/download/v$DXVK_VERSION/dxvk-$DXVK_VERSION.tar.gz" \
        "$DXVK_SHA256" -z d3d11.dll dxgi.dll d3d10core.dll
fi
if [[ $want == all || $want == vkd3d-proton ]]; then
    fetch vkd3d-proton "$VKD3D_VERSION" \
        "https://github.com/HansKristian-Work/vkd3d-proton/releases/download/v$VKD3D_VERSION/vkd3d-proton-$VKD3D_VERSION.tar.zst" \
        "$VKD3D_SHA256" --zstd d3d12.dll d3d12core.dll
fi
