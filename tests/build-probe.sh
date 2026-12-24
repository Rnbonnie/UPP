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

# Graphics probes: vulkan-1.dll bridge and D3D11 through DXVK (tests/test_graphics.py).
mkdir -p target/graphics
cp tests/graphics/MicrosoftGame.config target/graphics/
"$cc" -O2 -Werror -fno-builtin -c tests/graphics/vulkan.c -o target/vulkan.obj
lld-link /nodefaultlib /entry:vulkan_entry /subsystem:windows \
  /out:target/graphics/VulkanProbe.exe target/vulkan.obj \
  "$("$cc" -print-file-name=libuser32.a)" "$("$cc" -print-file-name=libkernel32.a)"
"$cc" -O2 -Werror -fno-builtin -c tests/graphics/d3d11.c -o target/d3d11.obj
lld-link /nodefaultlib /entry:d3d11_entry /subsystem:windows \
  /out:target/graphics/D3D11Probe.exe target/d3d11.obj \
  "$("$cc" -print-file-name=libuser32.a)" "$("$cc" -print-file-name=libkernel32.a)"
"$cc" -O2 -Werror -fno-builtin -c tests/graphics/d3d12.c -o target/d3d12.obj
lld-link /nodefaultlib /entry:d3d12_entry /subsystem:windows \
  /out:target/graphics/D3D12Probe.exe target/d3d12.obj \
  "$("$cc" -print-file-name=libuser32.a)" "$("$cc" -print-file-name=libkernel32.a)"
