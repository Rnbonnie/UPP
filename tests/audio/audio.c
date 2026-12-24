/* WASAPI probe. Walks the shared-mode, event-driven sequence FMOD's WASAPI output uses:
   enumerate the render endpoint, read its property store, activate IAudioClient, render
   a quiet 440 Hz sine for about half a second and check the device clock and the event
   cadence. With fmod.dll next to the EXE it also plays an FMOD oscillator through it. */
#define COBJMACROS
#include <initguid.h>
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <functiondiscoverykeys_devpkey.h>

static void say(const char *text) {
    DWORD n = 0;
    while (text[n]) n++;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), text, n, &n, NULL);
}
static void say_num(const char *label, long long v) {
    char buf[64], digits[24];
    int i = 0, j = 0;
    while (*label) buf[i++] = *label++;
    if (v < 0) { buf[i++] = '-'; v = -v; }
    do { digits[j++] = (char)('0' + v % 10); v /= 10; } while (v);
    while (j) buf[i++] = digits[--j];
    buf[i++] = '\n';
    buf[i] = 0;
    say(buf);
}

/* Parabolic sine approximation: no libm in a /nodefaultlib probe. */
static float sine(float phase) { /* phase in [0, 1) */
    float x = phase * 2.0f - 1.0f; /* [-1, 1) maps to [-pi, pi) */
    return -4.0f * x * (1.0f - (x < 0 ? -x : x));
}

/* Endpoint notifications: FMOD registers one to follow default-device changes. */
static HRESULT STDMETHODCALLTYPE nc_qi(IMMNotificationClient *t, REFIID r, void **p) {
    (void)r;
    *p = t;
    return S_OK;
}
static ULONG STDMETHODCALLTYPE nc_ref(IMMNotificationClient *t) { (void)t; return 1; }
static HRESULT STDMETHODCALLTYPE nc_state(IMMNotificationClient *t, LPCWSTR id, DWORD s) {
    (void)t; (void)id; (void)s;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE nc_id(IMMNotificationClient *t, LPCWSTR id) {
    (void)t; (void)id;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE nc_default(IMMNotificationClient *t, EDataFlow f, ERole r, LPCWSTR id) {
    (void)t; (void)f; (void)r; (void)id;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE nc_prop(IMMNotificationClient *t, LPCWSTR id, const PROPERTYKEY k) {
    (void)t; (void)id; (void)k;
    return S_OK;
}
static IMMNotificationClientVtbl nc_vtbl = {nc_qi, nc_ref, nc_ref, nc_state, nc_id, nc_id, nc_default, nc_prop};
static IMMNotificationClient notify = {&nc_vtbl};

static int wasapi(void) {
    IMMDeviceEnumerator *en;
    if (FAILED(CoCreateInstance(&CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &IID_IMMDeviceEnumerator,
                                (void **)&en)))
        return 10;
    if (FAILED(IMMDeviceEnumerator_RegisterEndpointNotificationCallback(en, &notify))) return 11;

    IMMDeviceCollection *coll;
    UINT count = 0;
    if (FAILED(IMMDeviceEnumerator_EnumAudioEndpoints(en, eRender, DEVICE_STATE_ACTIVE, &coll))) return 12;
    if (FAILED(IMMDeviceCollection_GetCount(coll, &count)) || count < 1) return 13;
    IMMDevice *dev;
    if (FAILED(IMMDeviceCollection_Item(coll, 0, &dev))) return 14;
    LPWSTR id = NULL;
    if (FAILED(IMMDevice_GetId(dev, &id)) || !id || !id[0]) return 15;
    CoTaskMemFree(id);

    IMMEndpoint *ep;
    EDataFlow flow = eAll;
    if (FAILED(IMMDevice_QueryInterface(dev, &IID_IMMEndpoint, (void **)&ep))) return 16;
    if (FAILED(IMMEndpoint_GetDataFlow(ep, &flow)) || flow != eRender) return 17;
    IMMEndpoint_Release(ep);

    IPropertyStore *props;
    PROPVARIANT v;
    if (FAILED(IMMDevice_OpenPropertyStore(dev, STGM_READ, &props))) return 18;
    PropVariantInit(&v);
    if (FAILED(IPropertyStore_GetValue(props, &PKEY_Device_FriendlyName, &v)) || v.vt != VT_LPWSTR ||
        !v.pwszVal[0])
        return 19;
    PropVariantClear(&v);
    if (FAILED(IPropertyStore_GetValue(props, &PKEY_AudioEngine_DeviceFormat, &v)) || v.vt != VT_BLOB ||
        v.blob.cbSize < sizeof(WAVEFORMATEX) || ((WAVEFORMATEX *)v.blob.pBlobData)->nChannels < 1)
        return 20;
    PropVariantClear(&v);
    IPropertyStore_Release(props);
    IMMDevice_Release(dev);
    IMMDeviceCollection_Release(coll);

    if (IMMDeviceEnumerator_GetDefaultAudioEndpoint(en, eRender, eConsole, &dev) != S_OK) return 21;
    IAudioClient *ac;
    if (FAILED(IMMDevice_Activate(dev, &IID_IAudioClient, CLSCTX_ALL, NULL, (void **)&ac))) return 22;
    WAVEFORMATEX *fmt;
    if (FAILED(IAudioClient_GetMixFormat(ac, &fmt)) || fmt->nChannels < 1 || fmt->nSamplesPerSec < 8000)
        return 23;
    WAVEFORMATEX *closest = NULL;
    if (IAudioClient_IsFormatSupported(ac, AUDCLNT_SHAREMODE_SHARED, fmt, &closest) != S_OK) return 24;
    REFERENCE_TIME period, min_period;
    if (FAILED(IAudioClient_GetDevicePeriod(ac, &period, &min_period)) || period <= 0) return 25;
    if (IAudioClient_Start(ac) != AUDCLNT_E_NOT_INITIALIZED) return 26;
    if (FAILED(IAudioClient_Initialize(ac, AUDCLNT_SHAREMODE_SHARED,
                                       AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_NOPERSIST,
                                       0, 0, fmt, NULL)))
        return 27;
    UINT32 frames;
    if (FAILED(IAudioClient_GetBufferSize(ac, &frames)) || frames < fmt->nSamplesPerSec / 200) return 28;
    if (IAudioClient_Start(ac) != AUDCLNT_E_EVENTHANDLE_NOT_SET) return 29;
    HANDLE event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (FAILED(IAudioClient_SetEventHandle(ac, event))) return 30;
    IAudioRenderClient *rc;
    IAudioClock *clock;
    UINT64 freq, pos0, pos1;
    if (FAILED(IAudioClient_GetService(ac, &IID_IAudioRenderClient, (void **)&rc))) return 31;
    if (FAILED(IAudioClient_GetService(ac, &IID_IAudioClock, (void **)&clock))) return 32;
    if (FAILED(IAudioClock_GetFrequency(clock, &freq)) || !freq) return 33;
    IAudioClock_GetPosition(clock, &pos0, NULL);

    /* Assume float output; the mix format of a shared-mode endpoint is float32. */
    int ch = fmt->nChannels;
    float phase = 0, step = 440.0f / (float)fmt->nSamplesPerSec;
    BYTE *data;
    UINT32 padding;
    int events = 0, timeouts = 0;
    if (FAILED(IAudioRenderClient_GetBuffer(rc, frames, &data))) return 34;
    if (FAILED(IAudioRenderClient_ReleaseBuffer(rc, frames, AUDCLNT_BUFFERFLAGS_SILENT))) return 35;
    if (FAILED(IAudioClient_Start(ac))) return 36;
    DWORD start = GetTickCount();
    while (GetTickCount() - start < 500) {
        if (WaitForSingleObject(event, 200) != WAIT_OBJECT_0) {
            if (++timeouts > 2) return 37;
            continue;
        }
        events++;
        if (FAILED(IAudioClient_GetCurrentPadding(ac, &padding)) || padding > frames) return 38;
        UINT32 n = frames - padding;
        if (!n) continue;
        if (FAILED(IAudioRenderClient_GetBuffer(rc, n, &data))) return 39;
        float *out = (float *)data;
        for (UINT32 i = 0; i < n; i++) {
            float s = 0.05f * sine(phase); /* about -26 dBFS */
            phase += step;
            if (phase >= 1.0f) phase -= 1.0f;
            for (int c = 0; c < ch; c++) *out++ = s;
        }
        if (FAILED(IAudioRenderClient_ReleaseBuffer(rc, n, 0))) return 40;
    }
    if (FAILED(IAudioClient_Stop(ac))) return 41;
    IAudioClock_GetPosition(clock, &pos1, NULL);
    say_num("events=", events);
    say_num("played_ms=", (long long)((pos1 - pos0) * 1000 / freq));
    /* 10 ms periods for 500 ms; allow for a slow CI host. */
    if (events < 20 || events > 100) return 42;
    if ((pos1 - pos0) * 1000 / freq < 250) return 43;
    if (IAudioClient_Stop(ac) != S_FALSE) return 44;
    IAudioClient_Reset(ac);

    CoTaskMemFree(fmt);
    IAudioClock_Release(clock);
    IAudioRenderClient_Release(rc);
    IAudioClient_Release(ac);
    IMMDevice_Release(dev);
    CloseHandle(event);
    if (FAILED(IMMDeviceEnumerator_UnregisterEndpointNotificationCallback(en, &notify))) return 45;
    IMMDeviceEnumerator_Release(en);
    return 0;
}

/* Minimal FMOD Core C API (2.03). */
typedef int (*fmod_create)(void **sys, unsigned version);
typedef int (*fmod_init)(void *sys, int channels, unsigned flags, void *extra);
typedef int (*fmod_get_int)(void *sys, int *v);
typedef int (*fmod_create_dsp)(void *sys, int type, void **dsp);
typedef int (*fmod_play_dsp)(void *sys, void *dsp, void *group, int paused, void **chan);
typedef int (*fmod_dsp_int)(void *dsp, int index, int v);
typedef int (*fmod_dsp_float)(void *dsp, int index, float v);
typedef int (*fmod_chan_volume)(void *chan, float v);
typedef int (*fmod_chan_paused)(void *chan, int paused);
typedef int (*fmod_sys)(void *sys);

static int fmod_play(void) {
    HMODULE m = LoadLibraryW(L"fmod.dll");
    if (!m) return 50;
#define F(type, name) type name = (type)(void *)GetProcAddress(m, "FMOD_" #name); if (!name) return 51
    F(fmod_create, System_Create);
    F(fmod_init, System_Init);
    F(fmod_get_int, System_GetOutput);
    F(fmod_get_int, System_GetNumDrivers);
    F(fmod_create_dsp, System_CreateDSPByType);
    F(fmod_play_dsp, System_PlayDSP);
    F(fmod_dsp_int, DSP_SetParameterInt);
    F(fmod_dsp_float, DSP_SetParameterFloat);
    F(fmod_chan_volume, Channel_SetVolume);
    F(fmod_chan_paused, Channel_SetPaused);
    F(fmod_sys, System_Update);
    F(fmod_sys, System_Close);
    F(fmod_sys, System_Release);
    void *sys, *dsp, *chan;
    int output = -1, drivers = 0, rc;
    if ((rc = System_Create(&sys, 0x00020300))) return say_num("FMOD_System_Create=", rc), 52;
    if ((rc = System_Init(sys, 32, 0, NULL))) return say_num("FMOD_System_Init=", rc), 53;
    System_GetOutput(sys, &output);
    System_GetNumDrivers(sys, &drivers);
    say_num("fmod output=", output);
    say_num("fmod drivers=", drivers);
    if (output != 6 /* FMOD_OUTPUTTYPE_WASAPI */ || drivers < 1) return 54;
    if (System_CreateDSPByType(sys, 2 /* OSCILLATOR */, &dsp)) return 55;
    DSP_SetParameterInt(dsp, 0, 0);          /* sine */
    DSP_SetParameterFloat(dsp, 1, 660.0f);  /* Hz */
    /* Start paused so the first mixed block already has the low volume. */
    if (System_PlayDSP(sys, dsp, NULL, 1, &chan)) return 56;
    Channel_SetVolume(chan, 0.05f);
    Channel_SetPaused(chan, 0);
    for (int i = 0; i < 60; i++) {
        System_Update(sys);
        Sleep(20);
    }
    if (System_Close(sys) || System_Release(sys)) return 57;
    return 0;
}

int audio_entry(void) {
    if (FAILED(CoInitializeEx(NULL, COINIT_MULTITHREADED))) return 1;
    int rc = wasapi();
    if (rc) return rc;
    say("wasapi probe passed\n");
    if (GetFileAttributesW(L"fmod.dll") != INVALID_FILE_ATTRIBUTES) {
        if ((rc = fmod_play())) return rc;
        say("fmod probe passed\n");
    }
    return 0;
}
