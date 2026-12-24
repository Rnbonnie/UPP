/* Vulkan probe: loads vulkan-1.dll like DXVK does, creates a VK_KHR_win32_surface on a
   Win32 window and presents FRAMES frames cleared to changing colours.
   Prints "vulkan probe passed" and the device name on success. */
#define VK_USE_PLATFORM_WIN32_KHR
#define VK_NO_PROTOTYPES
#include <windows.h>
#include <vulkan/vulkan.h>

#define FRAMES 30

/* No CRT: the compiler may still emit calls to these. */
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
static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

#define FAIL(code, what) do { say("vulkan probe failed: " what "\n"); return code; } while (0)
#define CHECK(call, code) do { VkResult r_ = (call); if (r_ != VK_SUCCESS) { say_num(#call " -> ", r_); return code; } } while (0)

static PFN_vkGetInstanceProcAddr gipa;
#define LOAD(inst, name) PFN_##name name = (PFN_##name)gipa(inst, #name); if (!name) FAIL(40, #name)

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

int vulkan_entry(void) {
    HINSTANCE inst = GetModuleHandleW(NULL);
    WNDCLASSEXW wc = {sizeof wc};
    wc.lpfnWndProc = proc;
    wc.hInstance = inst;
    wc.lpszClassName = L"UppVulkanProbe";
    if (!RegisterClassExW(&wc)) FAIL(10, "RegisterClassExW");
    HWND hwnd = CreateWindowExW(0, L"UppVulkanProbe", L"UPP Vulkan probe", WS_OVERLAPPEDWINDOW,
                                CW_USEDEFAULT, CW_USEDEFAULT, 640, 400, NULL, NULL, inst, NULL);
    if (!hwnd) FAIL(11, "CreateWindowExW");
    ShowWindow(hwnd, SW_SHOW);
    pump();

    HMODULE vk = LoadLibraryA("vulkan-1.dll");
    if (!vk) FAIL(12, "LoadLibrary(vulkan-1.dll)");
    gipa = (PFN_vkGetInstanceProcAddr)(void *)GetProcAddress(vk, "vkGetInstanceProcAddr");
    if (!gipa) FAIL(13, "vkGetInstanceProcAddr");

    LOAD(NULL, vkEnumerateInstanceExtensionProperties);
    LOAD(NULL, vkCreateInstance);
    uint32_t count = 0;
    static VkExtensionProperties exts[64];
    CHECK(vkEnumerateInstanceExtensionProperties(NULL, &count, NULL), 14);
    if (count > 64) count = 64;
    CHECK(vkEnumerateInstanceExtensionProperties(NULL, &count, exts), 15);
    int win32 = 0;
    for (uint32_t i = 0; i < count; i++) {
        if (same(exts[i].extensionName, VK_KHR_WIN32_SURFACE_EXTENSION_NAME)) win32 = 1;
        if (same(exts[i].extensionName, "VK_KHR_wayland_surface")) FAIL(16, "host window system extension visible");
    }
    if (!win32) FAIL(17, "VK_KHR_win32_surface missing");

    const char *inst_exts[] = {VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_WIN32_SURFACE_EXTENSION_NAME};
    VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "UPP Vulkan probe";
    app.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo ici = {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = 2;
    ici.ppEnabledExtensionNames = inst_exts;
    VkInstance instance;
    CHECK(vkCreateInstance(&ici, NULL, &instance), 18);

    LOAD(instance, vkCreateWin32SurfaceKHR);
    LOAD(instance, vkEnumeratePhysicalDevices);
    LOAD(instance, vkGetPhysicalDeviceProperties);
    LOAD(instance, vkGetPhysicalDeviceQueueFamilyProperties);
    LOAD(instance, vkGetPhysicalDeviceSurfaceSupportKHR);
    LOAD(instance, vkGetPhysicalDeviceSurfaceCapabilitiesKHR);
    LOAD(instance, vkGetPhysicalDeviceSurfaceFormatsKHR);
    LOAD(instance, vkCreateDevice);
    LOAD(instance, vkGetDeviceProcAddr);
    LOAD(instance, vkDestroySurfaceKHR);
    LOAD(instance, vkDestroyInstance);

    VkWin32SurfaceCreateInfoKHR sci = {VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR};
    sci.hinstance = inst;
    sci.hwnd = hwnd;
    VkSurfaceKHR surface;
    CHECK(vkCreateWin32SurfaceKHR(instance, &sci, NULL, &surface), 19);

    VkPhysicalDevice pds[8];
    count = 8;
    vkEnumeratePhysicalDevices(instance, &count, pds);
    VkPhysicalDevice pd = VK_NULL_HANDLE;
    uint32_t family = 0;
    for (uint32_t i = 0; i < count && !pd; i++) {
        VkQueueFamilyProperties qf[16];
        uint32_t n = 16;
        vkGetPhysicalDeviceQueueFamilyProperties(pds[i], &n, qf);
        for (uint32_t f = 0; f < n; f++) {
            VkBool32 ok = VK_FALSE;
            vkGetPhysicalDeviceSurfaceSupportKHR(pds[i], f, surface, &ok);
            if (ok && (qf[f].queueFlags & VK_QUEUE_GRAPHICS_BIT)) { pd = pds[i]; family = f; break; }
        }
    }
    if (!pd) FAIL(20, "no device can present to the window");
    VkPhysicalDeviceProperties props;
    vkGetPhysicalDeviceProperties(pd, &props);
    say("device: ");
    say(props.deviceName);
    say("\n");

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci = {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qci.queueFamilyIndex = family;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;
    const char *dev_exts[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    VkDeviceCreateInfo dci = {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = 1;
    dci.ppEnabledExtensionNames = dev_exts;
    VkDevice device;
    CHECK(vkCreateDevice(pd, &dci, NULL, &device), 21);

#define DLOAD(name) PFN_##name name = (PFN_##name)vkGetDeviceProcAddr(device, #name); if (!name) FAIL(41, #name)
    DLOAD(vkGetDeviceQueue);
    DLOAD(vkCreateSwapchainKHR);
    DLOAD(vkGetSwapchainImagesKHR);
    DLOAD(vkAcquireNextImageKHR);
    DLOAD(vkQueuePresentKHR);
    DLOAD(vkQueueSubmit);
    DLOAD(vkCreateCommandPool);
    DLOAD(vkAllocateCommandBuffers);
    DLOAD(vkBeginCommandBuffer);
    DLOAD(vkEndCommandBuffer);
    DLOAD(vkResetCommandBuffer);
    DLOAD(vkCmdPipelineBarrier);
    DLOAD(vkCmdClearColorImage);
    DLOAD(vkCreateFence);
    DLOAD(vkWaitForFences);
    DLOAD(vkResetFences);
    DLOAD(vkCreateSemaphore);
    DLOAD(vkDeviceWaitIdle);
    DLOAD(vkDestroySwapchainKHR);
    DLOAD(vkDestroyDevice);

    VkQueue queue;
    vkGetDeviceQueue(device, family, 0, &queue);

    VkSurfaceCapabilitiesKHR caps;
    CHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(pd, surface, &caps), 22);
    /* Windows semantics: the current extent is the client area. */
    RECT client;
    GetClientRect(hwnd, &client);
    if (caps.currentExtent.width != (uint32_t)client.right || caps.currentExtent.height != (uint32_t)client.bottom)
        FAIL(23, "surface extent differs from the client area");
    VkSurfaceFormatKHR formats[32];
    count = 32;
    vkGetPhysicalDeviceSurfaceFormatsKHR(pd, surface, &count, formats);
    if (!count) FAIL(24, "no surface formats");
    VkSurfaceFormatKHR format = formats[0];
    for (uint32_t i = 0; i < count; i++)
        if (formats[i].format == VK_FORMAT_B8G8R8A8_UNORM) format = formats[i];

    VkSwapchainCreateInfoKHR swci = {VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
    swci.surface = surface;
    swci.minImageCount = caps.minImageCount < 2 ? 2 : caps.minImageCount;
    if (caps.maxImageCount && swci.minImageCount > caps.maxImageCount) swci.minImageCount = caps.maxImageCount;
    swci.imageFormat = format.format;
    swci.imageColorSpace = format.colorSpace;
    swci.imageExtent = caps.currentExtent;
    swci.imageArrayLayers = 1;
    swci.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    swci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
    swci.preTransform = caps.currentTransform;
    swci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    swci.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    swci.clipped = VK_TRUE;
    VkSwapchainKHR swapchain;
    CHECK(vkCreateSwapchainKHR(device, &swci, NULL, &swapchain), 25);
    VkImage images[8];
    uint32_t image_count = 8;
    CHECK(vkGetSwapchainImagesKHR(device, swapchain, &image_count, images), 26);

    VkCommandPoolCreateInfo pci = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    pci.queueFamilyIndex = family;
    VkCommandPool pool;
    CHECK(vkCreateCommandPool(device, &pci, NULL, &pool), 27);
    VkCommandBufferAllocateInfo cai = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    cai.commandPool = pool;
    cai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cai.commandBufferCount = 1;
    VkCommandBuffer cmd;
    CHECK(vkAllocateCommandBuffers(device, &cai, &cmd), 28);
    VkFenceCreateInfo fci = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    VkFence fence;
    CHECK(vkCreateFence(device, &fci, NULL, &fence), 29);
    VkSemaphoreCreateInfo semci = {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    VkSemaphore acquired, rendered[8];
    CHECK(vkCreateSemaphore(device, &semci, NULL, &acquired), 30);
    for (uint32_t i = 0; i < image_count; i++) CHECK(vkCreateSemaphore(device, &semci, NULL, &rendered[i]), 30);

    for (int frame = 0; frame < FRAMES; frame++) {
        pump();
        uint32_t index;
        CHECK(vkAcquireNextImageKHR(device, swapchain, 2000000000ull, acquired, VK_NULL_HANDLE, &index), 31);
        CHECK(vkResetCommandBuffer(cmd, 0), 32);
        VkCommandBufferBeginInfo bi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
        CHECK(vkBeginCommandBuffer(cmd, &bi), 33);
        VkImageSubresourceRange range = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        VkImageMemoryBarrier b = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
        b.srcAccessMask = 0;
        b.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
        b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        b.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        b.image = images[index];
        b.subresourceRange = range;
        vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0,
                             0, NULL, 0, NULL, 1, &b);
        VkClearColorValue colour = {{frame / (float)FRAMES, 0.3f, 1.0f - frame / (float)FRAMES, 1.0f}};
        vkCmdClearColorImage(cmd, images[index], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &colour, 1, &range);
        b.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
        b.dstAccessMask = 0;
        b.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        b.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0,
                             0, NULL, 0, NULL, 1, &b);
        CHECK(vkEndCommandBuffer(cmd), 34);
        VkPipelineStageFlags wait_stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
        VkSubmitInfo si = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
        si.waitSemaphoreCount = 1;
        si.pWaitSemaphores = &acquired;
        si.pWaitDstStageMask = &wait_stage;
        si.commandBufferCount = 1;
        si.pCommandBuffers = &cmd;
        si.signalSemaphoreCount = 1;
        si.pSignalSemaphores = &rendered[index];
        CHECK(vkQueueSubmit(queue, 1, &si, fence), 35);
        VkPresentInfoKHR present = {VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
        present.waitSemaphoreCount = 1;
        present.pWaitSemaphores = &rendered[index];
        present.swapchainCount = 1;
        present.pSwapchains = &swapchain;
        present.pImageIndices = &index;
        VkResult pr = vkQueuePresentKHR(queue, &present);
        if (pr != VK_SUCCESS && pr != VK_SUBOPTIMAL_KHR) { say_num("vkQueuePresentKHR -> ", pr); return 36; }
        CHECK(vkWaitForFences(device, 1, &fence, VK_TRUE, 2000000000ull), 37);
        CHECK(vkResetFences(device, 1, &fence), 38);
    }
    say_num("presented frames: ", FRAMES);
    vkDeviceWaitIdle(device);
    vkDestroySwapchainKHR(device, swapchain, NULL);
    vkDestroyDevice(device, NULL);
    vkDestroySurfaceKHR(instance, surface, NULL);
    vkDestroyInstance(instance, NULL);
    DestroyWindow(hwnd);
    say("vulkan probe passed\n");
    return 0;
}
