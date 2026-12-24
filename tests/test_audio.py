"""WASAPI audio: the mingw probe in tests/audio, optionally driving Minecraft's fmod.dll."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPP = ROOT / "upp"
NIX_RUN = ROOT.parent / "furry_femboy/linux/scripts/nix-run.sh"
# Inside `nix develop` (or without Nix) tools are already on PATH.
WRAP = [] if os.environ.get("IN_NIX_SHELL") or not NIX_RUN.exists() else [NIX_RUN]
PROBE = ROOT / "target/audio"
MINECRAFT = ROOT / "packages/Microsoft.MinecraftUWP_1.26.7101.0_x64__8wekyb3d8bbwe"


def audio_server():
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", "/nonexistent"))
    return bool(os.environ.get("PULSE_SERVER")) or (runtime / "pulse/native").exists()


class AudioTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        subprocess.run([*WRAP, ROOT / "tests/audio/build.sh"], check=True)

    def run_probe(self, folder, **env):
        proc = subprocess.run([UPP, "run", folder], capture_output=True, text=True, timeout=60,
                              env={**os.environ, **env})
        log = proc.stdout + proc.stderr
        self.assertEqual(proc.returncode, 0, log[-4000:])
        return log

    def test_wasapi_event_driven_null_output(self):
        # The null sink runs on the wall clock: exactly one event per 10 ms period.
        log = self.run_probe(PROBE, TUX_AUDIO="null")
        self.assertIn("[upp-audio] CoCreateInstance(MMDeviceEnumerator) -> 0x0", log)
        self.assertIn("null output", log)
        self.assertIn("wasapi probe passed", log)
        events = int(re.search(r"events=(\d+)", log)[1])
        self.assertGreaterEqual(events, 40, log)

    @unittest.skipUnless(audio_server(), "no PulseAudio/PipeWire server")
    def test_wasapi_host_output(self):
        # Plays a quiet 440 Hz sine for half a second.
        log = self.run_probe(PROBE)
        self.assertRegex(log, r"IAudioClient: (pulse|alsa) output, 48000 Hz")
        self.assertIn("wasapi probe passed", log)

    @unittest.skipUnless((MINECRAFT / "fmod.dll").exists(), "Minecraft package not installed")
    def test_minecraft_fmod_plays_through_wasapi(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        folder = Path(tmp.name) / "fmod"
        shutil.copytree(PROBE, folder)
        shutil.copy(MINECRAFT / "fmod.dll", folder)
        # The VC++ runtime ships with older exports of the package; the complete package
        # relies on the system-wide copy in the guest System32, as on Windows.
        data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
        system32 = data / "upp/c_drive/Windows/System32"
        for name in ("vcruntime140.dll", "vcruntime140_1.dll"):
            source = next((d / name for d in (MINECRAFT, system32) if (d / name).is_file()), None)
            if source is None:
                self.skipTest(f"{name} is in neither the package nor {system32}")
            shutil.copy(source, folder)
        log = self.run_probe(folder, TUX_AUDIO="null", TUX_TRACE_AUDIO="1")
        self.assertIn("fmod output=6", log)  # FMOD_OUTPUTTYPE_WASAPI
        self.assertIn("IAudioClient::Initialize(flags=0x40000", log)  # event callback
        self.assertIn("fmod probe passed", log)
        # FMOD's mixer thread ran on our events and rendered the 0.05-volume sine.
        peaks = [float(p) for p in re.findall(r"underruns=\d+ peak=([\d.]+)", log)]
        self.assertTrue(any(0.01 < p < 0.1 for p in peaks), peaks)


if __name__ == "__main__":
    unittest.main()
