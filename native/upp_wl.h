/* Wayland toplevels for guest HWNDs. One connection, one dispatch thread.
   Events are delivered to a single callback on the dispatch thread. */
#ifndef UPP_WL_H
#define UPP_WL_H
#include <stdint.h>

enum {
    UPP_WL_CONFIGURE = 1, /* a = width, b = height, c = flags (1 maximized, 2 fullscreen, 4 activated) */
    UPP_WL_CLOSE = 2,
    UPP_WL_FOCUS = 3,     /* a = 1 keyboard enter, 0 leave */
    UPP_WL_MOTION = 4,    /* a = x, b = y (surface pixels) */
    UPP_WL_BUTTON = 5,    /* code = evdev button, a = pressed, b = x, c = y */
    UPP_WL_WHEEL = 6,     /* a = vertical, b = horizontal, in 1/120 notch units, Windows sign */
    UPP_WL_KEY = 7,       /* code = evdev key, a = pressed, b = repeat, utf32 = text, mods */
    UPP_WL_LEAVE = 8,     /* pointer left the surface */
};

enum { UPP_MOD_SHIFT = 1, UPP_MOD_CTRL = 2, UPP_MOD_ALT = 4, UPP_MOD_CAPS = 8, UPP_MOD_NUM = 16 };

typedef struct {
    uint32_t kind;
    uint64_t window;
    int32_t a, b, c;
    uint32_t code;
    uint32_t utf32;
    uint32_t mods;
} UppWlEvent;

typedef void (*UppWlCallback)(const UppWlEvent *event);
typedef struct UppWlWindow UppWlWindow;

/* 0 on success. Starts the dispatch thread. */
int upp_wl_connect(UppWlCallback callback);
UppWlWindow *upp_wl_create(uint64_t id, const char *title, int width, int height, uint32_t fill);
void upp_wl_set_title(UppWlWindow *w, const char *title);
void upp_wl_set_fullscreen(UppWlWindow *w, int on);
/* Requests a new client size; the window adopts it on its next frame. */
void upp_wl_resize(UppWlWindow *w, int width, int height);
/* Copies a top-down BGRX image into the window and commits it. */
void upp_wl_present(UppWlWindow *w, const uint32_t *pixels, int width, int height, int stride);
/* wl_display and wl_surface for a Vulkan VK_KHR_wayland_surface. */
void upp_wl_native(UppWlWindow *w, void **display, void **surface);
/* While on, UPP stops attaching its own buffers so a swapchain can present. */
void upp_wl_set_external(UppWlWindow *w, int on);
/* Hides the pointer over guest windows (Win32 ShowCursor). */
void upp_wl_show_cursor(int show);
void upp_wl_destroy(UppWlWindow *w);
#endif
