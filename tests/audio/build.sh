#!/usr/bin/env bash
# Build the WASAPI/FMOD audio probe into target/audio (run through nix-run.sh).
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p target/audio
cp tests/audio/MicrosoftGame.config target/audio/
cc=x86_64-w64-mingw32-gcc
"$cc" -O2 -Werror -Wall -c tests/audio/audio.c -o target/audio.obj
lld-link /nodefaultlib /entry:audio_entry /subsystem:windows \
  /out:target/audio/AudioProbe.exe target/audio.obj \
  "$("$cc" -print-file-name=libole32.a)" "$("$cc" -print-file-name=libkernel32.a)"
