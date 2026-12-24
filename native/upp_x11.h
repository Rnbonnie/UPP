/* X11 toplevels for guest HWNDs; same events and callback as the Wayland backend. */
#ifndef UPP_X11_H
#define UPP_X11_H
#include "upp_wl.h"

typedef struct UppX11Window UppX11Window;

/* 0 on success: libX11 loaded, display open, event thread running. */
int upp_x11_connect(UppWlCallback callback);
UppX11Window *upp_x11_create(uint64_t id, const char *title, int width, int height, uint32_t fill);
void upp_x11_set_title(UppX11Window *w, const char *title);
void upp_x11_set_fullscreen(UppX11Window *w, int on);
void upp_x11_resize(UppX11Window *w, int width, int height);
void upp_x11_present(UppX11Window *w, const uint32_t *pixels, int width, int height, int stride);
void upp_x11_show_cursor(int show);
/* Display* and Window for a Vulkan VK_KHR_xlib_surface. */
void upp_x11_native(UppX11Window *w, void **display, uint64_t *window);
void upp_x11_set_external(UppX11Window *w, int on);
void upp_x11_destroy(UppX11Window *w);
#endif
