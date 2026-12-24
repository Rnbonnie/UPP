/* GameInput v2 probe. Loads GameInputRedist.dll the way the GameInput import library does
   (GameInputInitialize with the v0 IID, then QueryInterface for v2), enumerates devices,
   and checks keyboard and mouse readings.
   With "gamepad.txt" next to the EXE it also waits for a controller to be plugged in,
   expects A held, left stick right and left trigger pressed, then waits for unplugging. */
#include <windows.h>
#include <stdint.h>
#include <stdbool.h>

typedef struct { void **vtbl; } Obj;
#define CALL(obj, slot, type, ...) (((type)((obj)->vtbl[slot]))((obj), ##__VA_ARGS__))

static const GUID IID_V0 = {0x11be2a7e, 0x4254, 0x445a, {0x9c, 0x09, 0xff, 0xc4, 0x0f, 0x00, 0x69, 0x18}};
static const GUID IID_V2 = {0xbbaa66d2, 0x837a, 0x40f7, {0xa3, 0x03, 0x91, 0x7d, 0x50, 0x09, 0x55, 0xf4}};

enum { KIND_KEYBOARD = 0x10, KIND_MOUSE = 0x20, KIND_GAMEPAD = 0x40000 };
enum { GP_A = 4, READING_NOT_FOUND = 0x838a0003 };

typedef struct {
    uint32_t buttons;
    float lt, rt, lx, ly, rx, ry;
} PadState;
typedef struct {
    uint32_t buttons, positions;
    int64_t x, y, ax, ay, wx, wy;
} MouseState;
typedef struct {
    uint16_t vendor, product, revision, usage_page, usage_id;
    uint8_t rest[86];
    uint32_t supported_input;
} InfoHead; /* first 100 bytes of GameInputDeviceInfo */

/* IGameInput v2 */
typedef HRESULT (*Query)(Obj *, const GUID *, Obj **);
typedef ULONG (*Release)(Obj *);
typedef uint64_t (*Timestamp)(Obj *);
typedef HRESULT (*CurrentReading)(Obj *, uint32_t, Obj *, Obj **);
typedef HRESULT (*RelativeReading)(Obj *, Obj *, uint32_t, Obj *, Obj **);
typedef void (*DeviceCallback)(uint64_t, void *, Obj *, uint64_t, uint32_t, uint32_t);
typedef HRESULT (*RegisterDevice)(Obj *, Obj *, uint32_t, uint32_t, uint32_t, void *, DeviceCallback, uint64_t *);
typedef bool (*Unregister)(Obj *, uint64_t);
/* IGameInputReading v2 */
typedef uint32_t (*InputKind)(Obj *);
typedef void (*GetDevice)(Obj *, Obj **);
typedef uint32_t (*KeyCount)(Obj *);
typedef bool (*GetMouse)(Obj *, MouseState *);
typedef bool (*GetPad)(Obj *, PadState *);
/* IGameInputDevice v2 */
typedef HRESULT (*DeviceInfo)(Obj *, const InfoHead **);
typedef uint32_t (*DeviceStatus)(Obj *);

static void say(const char *text) {
    DWORD n = 0;
    while (text[n]) n++;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), text, n, &n, NULL);
}

static Obj *volatile devices[16];
static volatile LONG device_count, pad_status = -1;
static Obj *volatile pad;

static void on_device(uint64_t token, void *ctx, Obj *device, uint64_t ts, uint32_t cur, uint32_t prev) {
    (void)token; (void)ts; (void)prev;
    if (ctx == (void *)1) {
        if (device_count < 16) devices[device_count++] = device;
    } else if (ctx == (void *)2) {
        pad = device;
        pad_status = (LONG)cur;
    }
}

static int wait_for(volatile LONG *value, LONG want) {
    for (int i = 0; i < 1000 && *value != want; i++) Sleep(10);
    return *value == want;
}

static int gamepad(Obj *gi) {
    uint64_t token = 0;
    if (CALL(gi, 8, RegisterDevice, NULL, KIND_GAMEPAD, 1, 1 /* async */, (void *)2, on_device, &token) != S_OK) return 40;
    say("gameinput probe waiting for gamepad\n");
    if (!wait_for(&pad_status, 1)) return 41;
    const InfoHead *info = NULL;
    if (CALL(pad, 3, DeviceInfo, &info) != S_OK || !(info->supported_input & KIND_GAMEPAD)) return 42;
    if (info->vendor != 0x045e || info->product != 0x028e || info->usage_id != 5) return 43;
    PadState s = {0};
    for (int i = 0; i < 500; i++) {
        Obj *r = NULL;
        if (CALL(gi, 4, CurrentReading, KIND_GAMEPAD, pad, &r) == S_OK) {
            bool ok = CALL(r, 18, GetPad, &s);
            CALL(r, 2, Release);
            if (!ok) return 44;
            if ((s.buttons & GP_A) && s.lx > 0.99f && s.lt > 0.99f) break;
        }
        Sleep(10);
    }
    if (!(s.buttons & GP_A) || s.lx < 0.99f || s.lt < 0.99f) return 45;
    say("gameinput probe saw gamepad\n");
    if (!wait_for(&pad_status, 0)) return 46;
    if (CALL(pad, 5, DeviceStatus) != 0) return 47;
    Obj *r = NULL;
    if (CALL(gi, 4, CurrentReading, KIND_GAMEPAD, NULL, &r) != (HRESULT)READING_NOT_FOUND || r) return 48;
    if (!CALL(gi, 12, Unregister, token)) return 49;
    return 0;
}

int gameinput_entry(void) {
    HMODULE dll = LoadLibraryW(L"GameInputRedist.dll");
    if (!dll) return 10;
    HRESULT (*init)(const GUID *, void **) = (void *)GetProcAddress(dll, "GameInputInitialize");
    if (!init) return 11;
    Obj *legacy = NULL, *gi = NULL;
    if (init(&IID_V0, (void **)&legacy) != S_OK || !legacy) return 12;
    if (CALL(legacy, 0, Query, &IID_V2, &gi) != S_OK || !gi) return 13;
    CALL(legacy, 2, Release);

    uint64_t t0 = CALL(gi, 3, Timestamp);
    Sleep(2);
    if (CALL(gi, 3, Timestamp) <= t0) return 14;

    uint64_t token = 0;
    if (CALL(gi, 8, RegisterDevice, NULL, KIND_KEYBOARD | KIND_MOUSE, 1, 2 /* blocking */, (void *)1, on_device, &token) != S_OK || !token)
        return 20;
    if (device_count != 2) return 21;
    uint32_t kinds = 0;
    for (int i = 0; i < device_count; i++) {
        const InfoHead *info = NULL;
        if (CALL(devices[i], 3, DeviceInfo, &info) != S_OK || !info) return 22;
        kinds |= info->supported_input;
        if (CALL(devices[i], 5, DeviceStatus) != 1) return 23;
    }
    if (kinds != (KIND_KEYBOARD | KIND_MOUSE)) return 24;
    if (!CALL(gi, 12, Unregister, token) || CALL(gi, 12, Unregister, token)) return 25;

    Obj *r = NULL, *next = NULL, *dev = NULL;
    if (CALL(gi, 4, CurrentReading, KIND_KEYBOARD, NULL, &r) != S_OK) return 30;
    if (CALL(r, 3, InputKind) != KIND_KEYBOARD || CALL(r, 12, KeyCount) != 0) return 31;
    CALL(r, 5, GetDevice, &dev);
    if (dev != devices[0] && dev != devices[1]) return 32;
    if (CALL(gi, 5, RelativeReading, r, KIND_KEYBOARD, NULL, &next) != (HRESULT)READING_NOT_FOUND || next) return 33;
    CALL(r, 2, Release);
    MouseState m = {0};
    if (CALL(gi, 4, CurrentReading, KIND_MOUSE, NULL, &r) != S_OK || !CALL(r, 14, GetMouse, &m)) return 34;
    if (m.positions != 2 || CALL(r, 18, GetPad, &(PadState){0})) return 35;
    CALL(r, 2, Release);

    if (GetFileAttributesW(L"gamepad.txt") != INVALID_FILE_ATTRIBUTES) {
        int rc = gamepad(gi);
        if (rc) return rc;
    }
    CALL(gi, 2, Release);
    say("gameinput probe passed\n");
    return 0;
}
