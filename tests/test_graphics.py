"""Graphics integration tests: vulkan-1.dll bridge, D3D11 (DXVK), D3D12 (vkd3d-proton).

Each probe opens a Win32 window, presents 30 frames and (for D3D) reads a cleared back
buffer back. They run on a private headless weston:
* cpu: pixman renderer + lavapipe (wl_shm swapchains), needs no GPU;
* gpu: GL renderer + the default Vulkan driver (dmabuf swapchains).
D3D tests need tools/fetch-dxvk.sh. Missing pieces skip the affected tests.
"""
import glob
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPP = ROOT / "upp"
NIX_RUN = ROOT.parent / "furry_femboy/linux/scripts/nix-run.sh"
# Inside `nix develop` (or without Nix) tools are already on PATH.
WRAP = [] if os.environ.get("IN_NIX_SHELL") or not NIX_RUN.exists() else [NIX_RUN]
PROBES = ROOT / "target/graphics"


def cache_dir(var, name):
    if os.environ.get(var):
        return Path(os.environ[var])
    base = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "upp" / name / "x64"


def lavapipe_icd():
    dirs = ["/run/opengl-driver/share/vulkan/icd.d", "/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"]
    dirs += [f"{d}/vulkan/icd.d" for d in os.environ.get("XDG_DATA_DIRS", "").split(":") if d]
    for d in dirs:
        found = sorted(glob.glob(f"{d}/lvp_icd*.json"))
        if found:
            return found[0]
    return None


class Weston:
    """A private headless compositor; None when it cannot start."""

    @staticmethod
    def start(test, renderer):
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if not runtime:
            test.skipTest("XDG_RUNTIME_DIR is not set")
        socket = f"upp-gfx-{os.getpid()}-{renderer}"
        log = tempfile.TemporaryFile()
        proc = subprocess.Popen([*WRAP, "weston", "--backend=headless", f"--renderer={renderer}",
                                 f"--socket={socket}", "--idle-time=0"],
                                stdout=log, stderr=subprocess.STDOUT)
        test.addCleanup(log.close)
        test.addCleanup(proc.wait)
        test.addCleanup(proc.terminate)
        for _ in range(150):
            if Path(runtime, socket).exists():
                return socket
            if proc.poll() is not None:
                test.skipTest(f"weston --renderer={renderer} is unavailable")
            time.sleep(0.1)
        test.skipTest("weston did not start")


class GraphicsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        subprocess.run([*WRAP, ROOT / "tests/build-probe.sh"], check=True)

    def run_probe(self, app_id, env, code=0):
        proc = subprocess.run([UPP, "run", PROBES, "--app-id", app_id, "--timeout", "40"],
                              capture_output=True, text=True, timeout=120,
                              env={**os.environ, **env})
        log = proc.stdout + proc.stderr
        if "host Vulkan loader (libvulkan.so.1) not found" in log:
            self.skipTest("no host Vulkan loader")
        self.assertEqual(proc.returncode, code, log[-6000:])
        return log

    def needs(self, app_id):
        if app_id == "D3D11" and not (cache_dir("UPP_DXVK_DIR", "dxvk") / "d3d11.dll").is_file():
            self.skipTest("DXVK is not installed (tools/fetch-dxvk.sh)")
        if app_id == "D3D12":
            for var, name, dll in [("UPP_DXVK_DIR", "dxvk", "dxgi.dll"), ("UPP_VKD3D_DIR", "vkd3d-proton", "d3d12.dll")]:
                if not (cache_dir(var, name) / dll).is_file():
                    self.skipTest(f"{name} is not installed (tools/fetch-dxvk.sh)")

    def present(self, app_id, renderer, driver_env):
        self.needs(app_id)
        socket = Weston.start(self, renderer)
        log = self.run_probe(app_id, {"WAYLAND_DISPLAY": socket, "UPP_HEADLESS": "", **driver_env})
        self.assertIn("vkCreateWin32SurfaceKHR(hwnd=", log)
        self.assertIn("vkQueuePresentKHR #1 -> 0", log)
        self.assertIn("presented frames: 30", log)
        if app_id != "Vulkan":
            self.assertIn("readback pixel: 0xff00ff00", log)
        self.assertIn(f"{app_id.lower()} probe passed", log)
        return log

    def cpu(self, app_id):
        icd = lavapipe_icd()
        if not icd:
            self.skipTest("lavapipe (lvp_icd.json) not found")
        log = self.present(app_id, "pixman", {"VK_DRIVER_FILES": icd, "VK_ICD_FILENAMES": icd})
        self.assertIn("llvmpipe", log)

    def gpu(self, app_id):
        self.present(app_id, "gl", {})

    def test_vulkan_cpu(self):
        self.cpu("Vulkan")

    def test_d3d11_cpu(self):
        self.cpu("D3D11")

    def test_d3d12_cpu(self):
        self.cpu("D3D12")

    def test_vulkan_gpu(self):
        self.gpu("Vulkan")

    def test_d3d11_gpu(self):
        self.gpu("D3D11")

    def test_d3d12_gpu(self):
        self.gpu("D3D12")

    def test_headless_window_has_no_surface(self):
        """Without a compositor the surface fails cleanly instead of crashing."""
        log = self.run_probe("Vulkan", {"UPP_HEADLESS": "1"}, code=19)
        self.assertIn("has no native surface", log)
        self.assertIn("vkCreateInstance(VK_KHR_surface VK_KHR_win32_surface) -> 0", log)

    def test_d3d_can_be_disabled(self):
        log = self.run_probe("D3D11", {"UPP_HEADLESS": "1", "UPP_D3D": "0"}, code=12)
        self.assertIn('LoadLibrary("d3d11.dll") failed', log)


if __name__ == "__main__":
    unittest.main()
