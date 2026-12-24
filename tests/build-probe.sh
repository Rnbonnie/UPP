#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/probe
cp tests/probe/AppxManifest.xml target/probe/
cc=x86_64-w64-mingw32-gcc
"$cc" -Os -Werror -c tests/probe/probe.c -o target/probe.obj
lld-link /nodefaultlib /entry:probe_entry /subsystem:windows /appcontainer \
  /out:target/probe/Probe.exe target/probe.obj \
  "$("$cc" -print-file-name=libruntimeobject.a)" "$("$cc" -print-file-name=libkernel32.a)"

mkdir -p target/dll-probe
cp tests/probe/AppxManifest.xml target/dll-probe/
"$cc" -Os -Werror -c tests/probe/guest_dll.c -o target/guest.obj
lld-link /dll /nodefaultlib /entry:DllMain /out:target/dll-probe/guest.dll \
  /implib:target/guest.lib target/guest.obj "$("$cc" -print-file-name=libkernel32.a)"
"$cc" -Os -Werror -DGUEST_DLL -c tests/probe/probe.c -o target/dll-probe.obj
lld-link /nodefaultlib /entry:probe_entry /subsystem:windows /appcontainer \
  /out:target/dll-probe/Probe.exe target/dll-probe.obj target/guest.lib \
  "$("$cc" -print-file-name=libruntimeobject.a)" "$("$cc" -print-file-name=libkernel32.a)"

mkdir -p target/window
cp tests/window/MicrosoftGame.config target/window/
"$cc" -O2 -Werror -c tests/window/window.c -o target/window.obj
lld-link /nodefaultlib /entry:window_entry /subsystem:windows \
  /out:target/window/WindowProbe.exe target/window.obj \
  "$("$cc" -print-file-name=libuser32.a)" "$("$cc" -print-file-name=libgdi32.a)" \
  "$("$cc" -print-file-name=libkernel32.a)"

mkdir -p target/gameinput
cp tests/gameinput/MicrosoftGame.config target/gameinput/
"$cc" -O2 -Werror -c tests/gameinput/gameinput.c -o target/gameinput.obj
lld-link /nodefaultlib /entry:gameinput_entry /subsystem:windows \
  /out:target/gameinput/GameInputProbe.exe target/gameinput.obj \
  "$("$cc" -print-file-name=libkernel32.a)"
