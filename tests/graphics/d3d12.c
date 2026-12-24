/* D3D12 probe: loads d3d12.dll and dxgi.dll at run time, creates a device, a flip-model
   swap chain on a Win32 window, clears and presents FRAMES frames, then reads a cleared
   back buffer back. Prints the adapter, then "d3d12 probe passed". */
#define COBJMACROS
#define WIDL_C_INLINE_WRAPPERS
#include <windows.h>
#include <initguid.h>
#include <d3d12.h>
#include <dxgi1_4.h>

#define FRAMES 30
#define BUFFERS 2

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
#define FAIL(code, what) do { say("d3d12 probe failed: " what "\n"); return code; } while (0)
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

static ID3D12CommandQueue *queue;
static ID3D12Fence *fence;
static UINT64 fence_value;
static HANDLE fence_event;

static int wait_gpu(void) {
    fence_value++;
    if (FAILED(ID3D12CommandQueue_Signal(queue, fence, fence_value))) return 0;
    if (ID3D12Fence_GetCompletedValue(fence) < fence_value) {
        if (FAILED(ID3D12Fence_SetEventOnCompletion(fence, fence_value, fence_event))) return 0;
        if (WaitForSingleObject(fence_event, 5000) != WAIT_OBJECT_0) return 0;
    }
    return 1;
}

static void transition(ID3D12GraphicsCommandList *list, ID3D12Resource *res, D3D12_RESOURCE_STATES from, D3D12_RESOURCE_STATES to) {
    D3D12_RESOURCE_BARRIER b = {0};
    b.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    b.Transition.pResource = res;
    b.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    b.Transition.StateBefore = from;
    b.Transition.StateAfter = to;
    ID3D12GraphicsCommandList_ResourceBarrier(list, 1, &b);
}

int d3d12_entry(void) {
    HINSTANCE inst = GetModuleHandleW(NULL);
    WNDCLASSEXW wc = {sizeof wc};
    wc.lpfnWndProc = proc;
    wc.hInstance = inst;
    wc.lpszClassName = L"UppD3D12Probe";
    if (!RegisterClassExW(&wc)) FAIL(10, "RegisterClassExW");
    HWND hwnd = CreateWindowExW(0, L"UppD3D12Probe", L"UPP D3D12 probe", WS_OVERLAPPEDWINDOW,
                                CW_USEDEFAULT, CW_USEDEFAULT, 640, 400, NULL, NULL, inst, NULL);
    if (!hwnd) FAIL(11, "CreateWindowExW");
    ShowWindow(hwnd, SW_SHOW);
    pump();

    HMODULE d3d = LoadLibraryW(L"d3d12.dll");
    HMODULE dxgi = LoadLibraryW(L"dxgi.dll");
    if (!d3d || !dxgi) FAIL(12, "LoadLibrary(d3d12.dll / dxgi.dll)");
    PFN_D3D12_CREATE_DEVICE create = (PFN_D3D12_CREATE_DEVICE)(void *)GetProcAddress(d3d, "D3D12CreateDevice");
    HRESULT (WINAPI *create_factory)(REFIID, void **) = (void *)GetProcAddress(dxgi, "CreateDXGIFactory1");
    if (!create || !create_factory) FAIL(13, "D3D12CreateDevice / CreateDXGIFactory1");

    IDXGIFactory4 *factory;
    CHECK(create_factory(&IID_IDXGIFactory4, (void **)&factory), 14);
    IDXGIAdapter1 *adapter;
    CHECK(IDXGIFactory4_EnumAdapters1(factory, 0, &adapter), 15);
    DXGI_ADAPTER_DESC1 desc;
    CHECK(IDXGIAdapter1_GetDesc1(adapter, &desc), 16);
    char name[128];
    int i = 0;
    for (; i < 127 && desc.Description[i]; i++) name[i] = desc.Description[i] < 128 ? (char)desc.Description[i] : '?';
    name[i] = 0;
    say("adapter: ");
    say(name);
    say("\n");

    ID3D12Device *dev;
    CHECK(create((IUnknown *)adapter, D3D_FEATURE_LEVEL_11_0, &IID_ID3D12Device, (void **)&dev), 17);
    D3D12_COMMAND_QUEUE_DESC qd = {0};
    qd.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
    CHECK(ID3D12Device_CreateCommandQueue(dev, &qd, &IID_ID3D12CommandQueue, (void **)&queue), 18);
    CHECK(ID3D12Device_CreateFence(dev, 0, D3D12_FENCE_FLAG_NONE, &IID_ID3D12Fence, (void **)&fence), 19);
    fence_event = CreateEventW(NULL, FALSE, FALSE, NULL);

    RECT client;
    GetClientRect(hwnd, &client);
    DXGI_SWAP_CHAIN_DESC1 sd = {0};
    sd.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    sd.SampleDesc.Count = 1;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sd.BufferCount = BUFFERS;
    sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    IDXGISwapChain1 *sc1;
    IDXGISwapChain3 *swap;
    CHECK(IDXGIFactory4_CreateSwapChainForHwnd(factory, (IUnknown *)queue, hwnd, &sd, NULL, NULL, &sc1), 20);
    CHECK(IDXGISwapChain1_QueryInterface(sc1, &IID_IDXGISwapChain3, (void **)&swap), 21);
    IDXGISwapChain3_GetDesc1(swap, &sd);
    if (sd.Width != (UINT)client.right || sd.Height != (UINT)client.bottom) FAIL(22, "swap chain differs from the client area");

    D3D12_DESCRIPTOR_HEAP_DESC hd = {0};
    hd.Type = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
    hd.NumDescriptors = BUFFERS;
    ID3D12DescriptorHeap *heap;
    CHECK(ID3D12Device_CreateDescriptorHeap(dev, &hd, &IID_ID3D12DescriptorHeap, (void **)&heap), 23);
    UINT step = ID3D12Device_GetDescriptorHandleIncrementSize(dev, D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    D3D12_CPU_DESCRIPTOR_HANDLE rtv[BUFFERS];
    ID3D12Resource *buffers[BUFFERS];
    for (UINT b = 0; b < BUFFERS; b++) {
        CHECK(IDXGISwapChain3_GetBuffer(swap, b, &IID_ID3D12Resource, (void **)&buffers[b]), 24);
        rtv[b] = ID3D12DescriptorHeap_GetCPUDescriptorHandleForHeapStart(heap);
        rtv[b].ptr += b * step;
        ID3D12Device_CreateRenderTargetView(dev, buffers[b], NULL, rtv[b]);
    }

    ID3D12CommandAllocator *alloc;
    ID3D12GraphicsCommandList *list;
    CHECK(ID3D12Device_CreateCommandAllocator(dev, D3D12_COMMAND_LIST_TYPE_DIRECT, &IID_ID3D12CommandAllocator, (void **)&alloc), 25);
    CHECK(ID3D12Device_CreateCommandList(dev, 0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc, NULL,
                                         &IID_ID3D12GraphicsCommandList, (void **)&list), 26);
    ID3D12GraphicsCommandList_Close(list);

    for (int frame = 0; frame < FRAMES; frame++) {
        pump();
        UINT idx = IDXGISwapChain3_GetCurrentBackBufferIndex(swap);
        CHECK(ID3D12CommandAllocator_Reset(alloc), 27);
        CHECK(ID3D12GraphicsCommandList_Reset(list, alloc, NULL), 28);
        transition(list, buffers[idx], D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET);
        float colour[4] = {0.2f, 1.0f - frame / (float)FRAMES, frame / (float)FRAMES, 1.0f};
        ID3D12GraphicsCommandList_ClearRenderTargetView(list, rtv[idx], colour, 0, NULL);
        transition(list, buffers[idx], D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT);
        CHECK(ID3D12GraphicsCommandList_Close(list), 29);
        ID3D12CommandQueue_ExecuteCommandLists(queue, 1, (ID3D12CommandList **)&list);
        CHECK(IDXGISwapChain3_Present(swap, 1, 0), 30);
        if (!wait_gpu()) FAIL(31, "fence wait");
    }
    say("presented frames: 30\n");

    /* Clear one back buffer to green and copy it into a readback buffer. */
    UINT idx = IDXGISwapChain3_GetCurrentBackBufferIndex(swap);
    D3D12_RESOURCE_DESC rd = ID3D12Resource_GetDesc(buffers[idx]);
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT fp;
    UINT64 total;
    ID3D12Device_GetCopyableFootprints(dev, &rd, 0, 1, 0, &fp, NULL, NULL, &total);
    D3D12_HEAP_PROPERTIES hp = {0};
    hp.Type = D3D12_HEAP_TYPE_READBACK;
    D3D12_RESOURCE_DESC bd = {0};
    bd.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    bd.Width = total;
    bd.Height = 1;
    bd.DepthOrArraySize = 1;
    bd.MipLevels = 1;
    bd.SampleDesc.Count = 1;
    bd.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    ID3D12Resource *readback;
    CHECK(ID3D12Device_CreateCommittedResource(dev, &hp, D3D12_HEAP_FLAG_NONE, &bd, D3D12_RESOURCE_STATE_COPY_DEST, NULL,
                                               &IID_ID3D12Resource, (void **)&readback), 32);
    CHECK(ID3D12CommandAllocator_Reset(alloc), 33);
    CHECK(ID3D12GraphicsCommandList_Reset(list, alloc, NULL), 34);
    transition(list, buffers[idx], D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET);
    float green[4] = {0.0f, 1.0f, 0.0f, 1.0f};
    ID3D12GraphicsCommandList_ClearRenderTargetView(list, rtv[idx], green, 0, NULL);
    transition(list, buffers[idx], D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION dst = {0}, src = {0};
    dst.pResource = readback;
    dst.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
    dst.PlacedFootprint = fp;
    src.pResource = buffers[idx];
    src.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
    ID3D12GraphicsCommandList_CopyTextureRegion(list, &dst, 0, 0, 0, &src, NULL);
    transition(list, buffers[idx], D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT);
    CHECK(ID3D12GraphicsCommandList_Close(list), 35);
    ID3D12CommandQueue_ExecuteCommandLists(queue, 1, (ID3D12CommandList **)&list);
    if (!wait_gpu()) FAIL(36, "fence wait");
    UINT *data;
    D3D12_RANGE range = {0, (SIZE_T)total};
    CHECK(ID3D12Resource_Map(readback, 0, &range, (void **)&data), 37);
    UINT pixel = data[(sd.Height / 2) * (fp.Footprint.RowPitch / 4) + sd.Width / 2];
    ID3D12Resource_Unmap(readback, 0, NULL);
    say_hex("readback pixel: ", pixel);
    if (pixel != 0xff00ff00) FAIL(38, "cleared colour not read back");
    CHECK(IDXGISwapChain3_Present(swap, 1, 0), 39);
    if (!wait_gpu()) FAIL(40, "fence wait");

    ID3D12Resource_Release(readback);
    for (UINT b = 0; b < BUFFERS; b++) ID3D12Resource_Release(buffers[b]);
    IDXGISwapChain3_Release(swap);
    IDXGISwapChain1_Release(sc1);
    ID3D12GraphicsCommandList_Release(list);
    ID3D12CommandAllocator_Release(alloc);
    ID3D12DescriptorHeap_Release(heap);
    ID3D12Fence_Release(fence);
    ID3D12CommandQueue_Release(queue);
    ID3D12Device_Release(dev);
    DestroyWindow(hwnd);
    say("d3d12 probe passed\n");
    return 0;
}
