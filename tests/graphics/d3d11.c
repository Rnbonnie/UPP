/* D3D11 probe: loads d3d11.dll at run time (as Minecraft does), creates a device and a
   flip-model swap chain on a Win32 window, clears and presents FRAMES frames.
   Prints the adapter, then "d3d11 probe passed". */
#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <dxgi.h>

#define FRAMES 30

void *memset(void *d, int c, size_t n) {
    volatile unsigned char *p = d;
    while (n--) *p++ = (unsigned char)c;
    return d;
}
void *memcpy(void *d, const void *s, size_t n) {
    volatile unsigned char *p = d;
    const unsigned char *q = s;
    while (n--) *p++ = *q++;
    return d;
}

static const GUID texture2d_iid = {0x6f15aaf2, 0xd208, 0x4e89, {0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c}};
static const GUID dxgi_device_iid = {0x54ec77fa, 0x1377, 0x44e6, {0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c}};

static void say(const char *text) {
    DWORD n = 0;
    while (text[n]) n++;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), text, n, &n, NULL);
}
static void say_hex(const char *label, unsigned long v) {
    char buf[64];
    int i = 0;
    while (*label) buf[i++] = *label++;
    buf[i++] = '0';
    buf[i++] = 'x';
    for (int s = 28; s >= 0; s -= 4) buf[i++] = "0123456789abcdef"[(v >> s) & 15];
    buf[i++] = '\n';
    buf[i] = 0;
    say(buf);
}
#define FAIL(code, what) do { say("d3d11 probe failed: " what "\n"); return code; } while (0)
#define CHECK(call, code) do { HRESULT hr_ = (call); if (FAILED(hr_)) { say_hex(#call " -> ", (unsigned long)hr_); return code; } } while (0)

static LRESULT CALLBACK proc(HWND hwnd, UINT msg, WPARAM w, LPARAM l) {
    if (msg == WM_DESTROY) { PostQuitMessage(0); return 0; }
    return DefWindowProcW(hwnd, msg, w, l);
}
static void pump(void) {
    MSG msg;
    while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

int d3d11_entry(void) {
    HINSTANCE inst = GetModuleHandleW(NULL);
    WNDCLASSEXW wc = {sizeof wc};
    wc.lpfnWndProc = proc;
    wc.hInstance = inst;
    wc.lpszClassName = L"UppD3D11Probe";
    if (!RegisterClassExW(&wc)) FAIL(10, "RegisterClassExW");
    HWND hwnd = CreateWindowExW(0, L"UppD3D11Probe", L"UPP D3D11 probe", WS_OVERLAPPEDWINDOW,
                                CW_USEDEFAULT, CW_USEDEFAULT, 640, 400, NULL, NULL, inst, NULL);
    if (!hwnd) FAIL(11, "CreateWindowExW");
    ShowWindow(hwnd, SW_SHOW);
    pump();

    HMODULE d3d = LoadLibraryW(L"d3d11.dll");
    if (!d3d) FAIL(12, "LoadLibrary(d3d11.dll)");
    PFN_D3D11_CREATE_DEVICE_AND_SWAP_CHAIN create =
        (PFN_D3D11_CREATE_DEVICE_AND_SWAP_CHAIN)(void *)GetProcAddress(d3d, "D3D11CreateDeviceAndSwapChain");
    if (!create) FAIL(13, "D3D11CreateDeviceAndSwapChain");

    DXGI_SWAP_CHAIN_DESC sd = {0};
    sd.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    sd.SampleDesc.Count = 1;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sd.BufferCount = 2;
    sd.OutputWindow = hwnd;
    sd.Windowed = TRUE;
    sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
    D3D_FEATURE_LEVEL level;
    IDXGISwapChain *swap;
    ID3D11Device *dev;
    ID3D11DeviceContext *ctx;
    CHECK(create(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, levels, 2, D3D11_SDK_VERSION, &sd, &swap, &dev, &level, &ctx), 14);
    say_hex("feature level: ", level);

    IDXGIDevice *dxgi;
    IDXGIAdapter *adapter;
    DXGI_ADAPTER_DESC desc;
    CHECK(ID3D11Device_QueryInterface(dev, &dxgi_device_iid, (void **)&dxgi), 15);
    CHECK(IDXGIDevice_GetAdapter(dxgi, &adapter), 16);
    CHECK(IDXGIAdapter_GetDesc(adapter, &desc), 17);
    char name[128];
    int i = 0;
    for (; i < 127 && desc.Description[i]; i++) name[i] = desc.Description[i] < 128 ? (char)desc.Description[i] : '?';
    name[i] = 0;
    say("adapter: ");
    say(name);
    say("\n");

    ID3D11Texture2D *back;
    ID3D11RenderTargetView *rtv;
    CHECK(IDXGISwapChain_GetBuffer(swap, 0, &texture2d_iid, (void **)&back), 18);
    D3D11_TEXTURE2D_DESC td;
    ID3D11Texture2D_GetDesc(back, &td);
    RECT client;
    GetClientRect(hwnd, &client);
    if (td.Width != (UINT)client.right || td.Height != (UINT)client.bottom) FAIL(19, "back buffer differs from the client area");
    CHECK(ID3D11Device_CreateRenderTargetView(dev, (ID3D11Resource *)back, NULL, &rtv), 20);

    for (int frame = 0; frame < FRAMES; frame++) {
        pump();
        float colour[4] = {1.0f - frame / (float)FRAMES, frame / (float)FRAMES, 0.4f, 1.0f};
        ID3D11DeviceContext_OMSetRenderTargets(ctx, 1, &rtv, NULL);
        ID3D11DeviceContext_ClearRenderTargetView(ctx, rtv, colour);
        CHECK(IDXGISwapChain_Present(swap, 1, 0), 21);
    }
    say("presented frames: 30\n");

    /* Read back a cleared back buffer: the GPU really executed the clear. */
    D3D11_TEXTURE2D_DESC sd2 = td;
    sd2.Usage = D3D11_USAGE_STAGING;
    sd2.BindFlags = 0;
    sd2.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    sd2.MiscFlags = 0;
    ID3D11Texture2D *staging;
    CHECK(ID3D11Device_CreateTexture2D(dev, &sd2, NULL, &staging), 22);
    float green[4] = {0.0f, 1.0f, 0.0f, 1.0f};
    ID3D11DeviceContext_ClearRenderTargetView(ctx, rtv, green);
    ID3D11DeviceContext_CopyResource(ctx, (ID3D11Resource *)staging, (ID3D11Resource *)back);
    D3D11_MAPPED_SUBRESOURCE map;
    CHECK(ID3D11DeviceContext_Map(ctx, (ID3D11Resource *)staging, 0, D3D11_MAP_READ, 0, &map), 23);
    UINT pixel = ((UINT *)map.pData)[td.Width / 2 + (td.Height / 2) * (map.RowPitch / 4)];
    ID3D11DeviceContext_Unmap(ctx, (ID3D11Resource *)staging, 0);
    say_hex("readback pixel: ", pixel);
    if (pixel != 0xff00ff00) FAIL(24, "cleared colour not read back");
    CHECK(IDXGISwapChain_Present(swap, 1, 0), 25);
    ID3D11Texture2D_Release(staging);
    ID3D11RenderTargetView_Release(rtv);
    ID3D11Texture2D_Release(back);
    IDXGISwapChain_Release(swap);
    ID3D11DeviceContext_Release(ctx);
    ID3D11Device_Release(dev);
    DestroyWindow(hwnd);
    say("d3d11 probe passed\n");
    return 0;
}
