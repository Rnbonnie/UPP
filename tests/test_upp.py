import json
import os
import shutil
import subprocess
import tempfile
import textwrap
import time
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPP = ROOT / "upp"
NIX_RUN = ROOT.parent / "furry_femboy/linux/scripts/nix-run.sh"
# Inside `nix develop` (or without Nix) tools are already on PATH.
WRAP = [] if os.environ.get("IN_NIX_SHELL") or not NIX_RUN.exists() else [NIX_RUN]
PROBE = ROOT / "target/probe"


class PackageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        subprocess.run([*WRAP, ROOT / "tests/build-probe.sh"], check=True)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / "Пример 1"
        shutil.copytree(PROBE, self.folder)
        self.xml = self.folder / "AppxManifest.xml"

    def call(self, mode, *flags, path=None, code=0, env=None):
        proc = subprocess.run([UPP, mode, path or self.folder, *flags],
                              capture_output=True, text=True, timeout=30,
                              env={**os.environ, **(env or {})})
        log = proc.stdout + proc.stderr
        self.assertEqual(proc.returncode, code, log)
        return log

    def change(self, before, after):
        self.xml.write_text(self.xml.read_text().replace(before, after))

    def test_local_dll_and_environment(self):
        path = ROOT / "target/dll-probe"
        self.assertIn("1 from local DLLs", self.call("inspect", path=path))
        self.assertIn("WinRT probe passed", self.call("run", path=path))

    def test_dll_from_framework_package(self):
        # guest.dll lives in a sibling framework package, as winget4tux lays them out.
        app = self.folder.parent / "UPP.Probe_1.0.0.0_x64__testid"
        shutil.copytree(ROOT / "target/dll-probe", app)
        framework = self.folder.parent / "UPP.Framework_1.2.0.0_x64__bx4z8pgcgf6h4"
        framework.mkdir()
        (app / "guest.dll").rename(framework / "guest.dll")
        (framework / "AppxManifest.xml").write_text(
            '<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10">'
            '<Identity Name="UPP.Framework" Publisher="CN=Local" Version="1.2.0.0" ProcessorArchitecture="x64"/>'
            '<Properties><Framework>true</Framework></Properties></Package>')
        xml = app / "AppxManifest.xml"
        dependency = '<PackageDependency Name="UPP.Framework" MinVersion="1.1.0.0" Publisher="CN=Local"/>'
        xml.write_text(xml.read_text().replace("</Dependencies>", dependency + "</Dependencies>"))
        log = self.call("inspect", path=app)
        self.assertIn("Package graph  UPP.Framework_1.2.0.0_x64__bx4z8pgcgf6h4", log)
        self.assertIn("1 from local DLLs", log)
        self.assertIn("WinRT probe passed", self.call("run", path=app))
        # A newer MinVersion or another publisher leaves the dependency out of the graph.
        for before, after in (('MinVersion="1.1.0.0"', 'MinVersion="2.0.0.0"'),
                              ('MinVersion="2.0.0.0" Publisher="CN=Local"', 'MinVersion="1.0.0.0" Publisher="CN=Other"')):
            xml.write_text(xml.read_text().replace(before, after))
            self.assertIn("Нет пакета зависимости  UPP.Framework", self.call("inspect", path=app))
            self.call("run", path=app, code=1)

    def test_store_reference_downloads_free_apps_only(self):
        # A stand-in for winget4tux: no network, it records how often install runs.
        stub = self.folder.parent / "w4t"
        (stub / "winget4tux").mkdir(parents=True)
        (stub / "winget4tux/__init__.py").write_text("class W4TError(Exception):\n    pass\n")
        (stub / "winget4tux/catalog.py").write_text(textwrap.dedent('''
            from types import SimpleNamespace
            def lookup(ref, market):
                return SimpleNamespace(title="Probe", product_id=ref.upper(), family_name="UPP.Probe_8wekyb3d8bbwe",
                                       is_free=ref != "9PAID0000000")
            def search(query, market):
                return [("9PROBE000001", "Probe " + query, "UPP", "UPP.Probe_8wekyb3d8bbwe")]
        '''))
        (stub / "winget4tux/install.py").write_text(textwrap.dedent(f'''
            import json, shutil
            from pathlib import Path
            def install(ref, packages, arch, market, version, force):
                count = Path({str(stub / "installs")!r})
                count.write_text(str(int(count.read_text() if count.exists() else 0) + 1))
                target = Path(packages) / "UPP.Probe_1.0.0.0_x64__8wekyb3d8bbwe"
                shutil.copytree({str(PROBE)!r}, target)
                (target / "package.json").write_text(json.dumps({{"Name": "UPP.Probe", "Version": "1.0.0.0",
                    "PackageFullName": target.name, "PackageFamilyName": "UPP.Probe_8wekyb3d8bbwe"}}))
                (target / ".w4t-source.json").write_text(json.dumps({{"ProductId": ref}}))
                print(target)
                return target
        '''))
        packages = self.folder.parent / "store"
        env = {"UPP_WINGET4TUX": str(stub), "UPP_PACKAGES": str(packages)}
        self.assertIn("9PROBE000001   Probe calc", self.call("search", path="calc", env=env))
        self.assertIn("WinRT probe passed", self.call("run", path="9probe000001", env=env))
        # Installed packages are found again by ProductId or PackageFamilyName without downloading.
        self.assertIn("WinRT probe passed", self.call("run", "--no-download", path="9PROBE000001", env=env))
        self.assertIn("UPP.Probe", self.call("inspect", path="UPP.Probe_8wekyb3d8bbwe", env=env))
        self.assertEqual((stub / "installs").read_text(), "1")
        self.assertIn("платный", self.call("install", path="9PAID0000000", env=env, code=1))
        self.assertIn("не установлен", self.call("inspect", "--no-download", path="9MISSING0000", env=env, code=1))
        self.assertEqual((stub / "installs").read_text(), "1")

    def test_exported_package_identity(self):
        shutil.copytree(ROOT / "target/dll-probe", self.folder, dirs_exist_ok=True)
        data = {"Name": "UPP.Probe", "Version": "1.0.0.0",
                "PackageFullName": "UPP.Probe_1.0.0.0_x64__testid",
                "PackageFamilyName": "UPP.Probe_testid"}
        (self.folder / "package.json").write_text(json.dumps(data), encoding="utf-8-sig")
        self.assertIn("UPP.Probe_testid", self.call("run"))
        self.change('Version="1.0.0.0"', 'Version="1.2.0.0"')
        self.call("run", code=1)

    def test_guest_observes_manifest_id(self):
        self.assertIn("WinRT probe passed", self.call("run"))
        self.change("ProbeApp", "OtherApp")
        self.call("run", code=17)

    def test_archive_is_inspection_only(self):
        archive = self.folder.parent / "test.msix"
        with zipfile.ZipFile(archive, "w") as z:
            for file in self.folder.iterdir():
                z.write(file, file.name.upper())
        log = self.call("inspect", path=archive)
        self.assertIn("10/10", log)
        self.assertNotIn("guest-dbg", log)
        self.call("run", path=archive, code=1)

    def test_selection_and_case(self):
        self.change("</Applications>", '<Application Id="Second" Executable="PROBE.EXE"/></Applications>')
        self.call("inspect", code=1)
        self.assertIn("10/10", self.call("inspect", "--app-id", "Second"))

    def test_block_parent_and_symlink(self):
        self.change("Probe.exe", "..\\outside.exe")
        self.call("inspect", code=1)
        self.change("..\\outside.exe", "link.exe")
        (self.folder / "link.exe").symlink_to(PROBE / "Probe.exe")
        self.call("inspect", code=1)

    def test_missing_import_skips_entry(self):
        exe = self.folder / "Probe.exe"
        exe.write_bytes(exe.read_bytes().replace(b"RoInitialize", b"RoUnresolved"))
        log = self.call("run", code=1)
        self.assertIn("RoUnresolved", log)
        self.assertNotIn("guest-dbg", log)

    def test_gdk_metadata_only(self):
        (self.folder / "MicrosoftGame.Config").write_text(
            '<Game><Identity Name="Example" Version="1.0.0.0"/>'
            '<ExecutableList><Executable Name="game.exe" Id="Game" TargetDeviceFamily="PC"/>'
            '</ExecutableList></Game>')
        log = self.call("inspect")
        self.assertIn("GDK", log)
        self.assertIn("PC", log)
        self.call("run", code=1)

    def test_window_messages_headless(self):
        log = self.call("run", path=ROOT / "target/window", env={"UPP_HEADLESS": "1"})
        self.assertIn("window probe passed", log)
        self.assertNotIn("Wayland window", log)

    def test_window_on_wayland_compositor(self):
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if not runtime:
            self.skipTest("XDG_RUNTIME_DIR is not set")
        socket = f"upp-test-{os.getpid()}"
        weston = subprocess.Popen([*WRAP, "weston", "--backend=headless", f"--socket={socket}",
                                   "--idle-time=0"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(weston.wait)
        self.addCleanup(weston.terminate)
        for _ in range(100):
            if Path(runtime, socket).exists():
                break
            if weston.poll() is not None:
                self.skipTest("weston is unavailable")
            time.sleep(0.1)
        else:
            self.skipTest("weston did not start")
        log = self.call("run", path=ROOT / "target/window",
                        env={"WAYLAND_DISPLAY": socket, "UPP_HEADLESS": ""})
        self.assertIn("Wayland window", log)
        # weston offers no xdg-decoration, so this also covers the client-side titlebar.
        self.assertIn("decorations client side", log)
        self.assertIn("window probe passed", log)

    def test_window_on_x11_server(self):
        xvfb = shutil.which("Xvfb")
        if not xvfb:
            self.skipTest("Xvfb is not installed")
        read, write = os.pipe()
        server = subprocess.Popen([xvfb, "-displayfd", str(write), "-screen", "0", "800x600x24", "-nolisten", "tcp"],
                                  pass_fds=[write], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.close(write)
        self.addCleanup(server.wait)
        self.addCleanup(server.terminate)
        with os.fdopen(read) as fd:
            display = fd.readline().strip()
        if not display:
            self.skipTest("Xvfb did not start")
        log = self.call("run", path=ROOT / "target/window",
                        env={"DISPLAY": f":{display}", "UPP_BACKEND": "x11", "UPP_HEADLESS": ""})
        self.assertIn("X11 window", log)
        self.assertIn("window probe passed", log)


if __name__ == "__main__":
    unittest.main()
