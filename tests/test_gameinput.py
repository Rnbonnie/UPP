"""GameInput integration tests: the mingw probe in tests/gameinput runs under UPP.

The hot-plug test creates a virtual Xbox 360 controller through /dev/uinput and is
skipped when uinput is not writable."""
import fcntl
import os
import shutil
import struct
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UPP = ROOT / "upp"
NIX_RUN = ROOT.parent / "furry_femboy/linux/scripts/nix-run.sh"
# Inside `nix develop` (or without Nix) tools are already on PATH.
WRAP = [] if os.environ.get("IN_NIX_SHELL") or not NIX_RUN.exists() else [NIX_RUN]
PROBE = ROOT / "target/gameinput"

EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST = 0x130, 0x131, 0x133, 0x134
BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL, BTN_THUMBR = 0x136, 0x137, 0x13a, 0x13b, 0x13c, 0x13d, 0x13e
ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_HAT0X, ABS_HAT0Y = 0, 1, 2, 3, 4, 5, 16, 17


def _ioc(direction, nr, size):
    return (direction << 30) | (size << 16) | (ord("U") << 8) | nr


UI_SET_EVBIT = _ioc(1, 100, 4)
UI_SET_KEYBIT = _ioc(1, 101, 4)
UI_SET_ABSBIT = _ioc(1, 103, 4)
UI_DEV_SETUP = _ioc(1, 3, 92)
UI_ABS_SETUP = _ioc(1, 4, 28)
UI_DEV_CREATE = _ioc(0, 1, 0)
UI_DEV_DESTROY = _ioc(0, 2, 0)


class VirtualPad:
    """A uinput gamepad that looks like a wired Xbox 360 controller."""

    def __init__(self):
        self.fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
        fcntl.ioctl(self.fd, UI_SET_EVBIT, EV_KEY)
        fcntl.ioctl(self.fd, UI_SET_EVBIT, EV_ABS)
        for key in (BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR, BTN_SELECT,
                    BTN_START, BTN_MODE, BTN_THUMBL, BTN_THUMBR):
            fcntl.ioctl(self.fd, UI_SET_KEYBIT, key)
        axes = {ABS_X: (-32768, 32767), ABS_Y: (-32768, 32767), ABS_RX: (-32768, 32767),
                ABS_RY: (-32768, 32767), ABS_Z: (0, 255), ABS_RZ: (0, 255),
                ABS_HAT0X: (-1, 1), ABS_HAT0Y: (-1, 1)}
        for code, (lo, hi) in axes.items():
            fcntl.ioctl(self.fd, UI_SET_ABSBIT, code)
            fcntl.ioctl(self.fd, UI_ABS_SETUP, struct.pack("HH6i", code, 0, 0, lo, hi, 0, 0, 0))
        name = b"UPP Test Pad"
        fcntl.ioctl(self.fd, UI_DEV_SETUP, struct.pack("4H80sI", 3, 0x045e, 0x028e, 0x114, name, 0))
        fcntl.ioctl(self.fd, UI_DEV_CREATE)

    def send(self, *events):
        for ty, code, value in events + ((EV_SYN, 0, 0),):
            os.write(self.fd, struct.pack("qqHHi", 0, 0, ty, code, value))

    def close(self):
        fcntl.ioctl(self.fd, UI_DEV_DESTROY)
        os.close(self.fd)


class GameInputTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        subprocess.run([*WRAP, ROOT / "tests/build-probe.sh"], check=True)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name) / "GameInput probe"
        shutil.copytree(PROBE, self.folder)
        self.env = {**os.environ, "UPP_HEADLESS": "1"}

    def test_keyboard_and_mouse_devices(self):
        proc = subprocess.run([UPP, "run", self.folder], capture_output=True, text=True,
                              timeout=60, env={**self.env, "UPP_GAMEINPUT_EVDEV": "0"})
        log = proc.stdout + proc.stderr
        self.assertEqual(proc.returncode, 0, log)
        self.assertIn("GameInput v2 devices: Keyboard, Mouse", log)
        self.assertIn("gameinput probe passed", log)

    def test_controller_hotplug(self):
        if not os.access("/dev/uinput", os.W_OK):
            self.skipTest("/dev/uinput is not writable")
        (self.folder / "gamepad.txt").write_text("1")
        proc = subprocess.Popen([UPP, "run", self.folder], stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, env=self.env)
        timer = threading.Timer(60, proc.kill)
        timer.start()
        self.addCleanup(timer.cancel)
        lines, pad = [], None
        try:
            for line in proc.stdout:
                lines.append(line)
                if "waiting for gamepad" in line:
                    pad = VirtualPad()
                    pad.send((EV_KEY, BTN_SOUTH, 1), (EV_ABS, ABS_X, 32767), (EV_ABS, ABS_Z, 255))
                elif "saw gamepad" in line and pad:
                    pad.close()
                    pad = None
        finally:
            if pad:
                pad.close()
        log = "".join(lines)
        self.assertEqual(proc.wait(), 0, log)
        self.assertIn('controller /dev/input/event', log)
        self.assertIn("UPP Test Pad", log)
        self.assertIn("disconnected", log)
        self.assertIn("gameinput probe passed", log)


if __name__ == "__main__":
    unittest.main()
