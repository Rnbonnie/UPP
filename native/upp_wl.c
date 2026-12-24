/* Wayland backend for guest windows: xdg-shell toplevels with shared-memory buffers,
   server-side decorations when the compositor offers them, pointer and xkbcommon keyboard.
   The stable xdg-shell wire descriptors are written out below (no wayland-scanner). */
#define _GNU_SOURCE
#include "upp_wl.h"

#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/timerfd.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>

/* ---- xdg-shell and xdg-decoration descriptors ---- */
static const struct wl_interface xdg_surface_iface, xdg_toplevel_iface, deco_iface;
static const struct wl_interface *t_null[4] = {NULL, NULL, NULL, NULL};
static const struct wl_interface *t_get_surface[] = {&xdg_surface_iface, &wl_surface_interface};
static const struct wl_interface *t_get_toplevel[] = {&xdg_toplevel_iface};
static const struct wl_interface *t_parent[] = {&xdg_toplevel_iface};
static const struct wl_interface *t_menu[] = {&wl_seat_interface, NULL, NULL, NULL};
static const struct wl_interface *t_move[] = {&wl_seat_interface, NULL};
static const struct wl_interface *t_resize[] = {&wl_seat_interface, NULL, NULL};
static const struct wl_interface *t_fullscreen[] = {&wl_output_interface};
static const struct wl_interface *t_get_deco[] = {&deco_iface, &xdg_toplevel_iface};

static const struct wl_message wm_base_req[] = {
    {"destroy", "", t_null}, {"create_positioner", "n", t_null},
    {"get_xdg_surface", "no", t_get_surface}, {"pong", "u", t_null}};
static const struct wl_message wm_base_ev[] = {{"ping", "u", t_null}};
static const struct wl_interface wm_base_iface = {"xdg_wm_base", 2, 4, wm_base_req, 1, wm_base_ev};

static const struct wl_message xdg_surface_req[] = {
    {"destroy", "", t_null}, {"get_toplevel", "n", t_get_toplevel}, {"get_popup", "n?oo", t_null},
    {"set_window_geometry", "iiii", t_null}, {"ack_configure", "u", t_null}};
static const struct wl_message xdg_surface_ev[] = {{"configure", "u", t_null}};
static const struct wl_interface xdg_surface_iface = {"xdg_surface", 2, 5, xdg_surface_req, 1, xdg_surface_ev};

static const struct wl_message toplevel_req[] = {
    {"destroy", "", t_null}, {"set_parent", "?o", t_parent}, {"set_title", "s", t_null},
    {"set_app_id", "s", t_null}, {"show_window_menu", "ouii", t_menu}, {"move", "ou", t_move},
    {"resize", "ouu", t_resize}, {"set_max_size", "ii", t_null}, {"set_min_size", "ii", t_null},
    {"set_maximized", "", t_null}, {"unset_maximized", "", t_null},
    {"set_fullscreen", "?o", t_fullscreen}, {"unset_fullscreen", "", t_null},
    {"set_minimized", "", t_null}};
static const struct wl_message toplevel_ev[] = {{"configure", "iia", t_null}, {"close", "", t_null}};
static const struct wl_interface xdg_toplevel_iface = {"xdg_toplevel", 2, 14, toplevel_req, 2, toplevel_ev};

static const struct wl_message deco_mgr_req[] = {{"destroy", "", t_null}, {"get_toplevel_decoration", "no", t_get_deco}};
static const struct wl_interface deco_mgr_iface = {"zxdg_decoration_manager_v1", 1, 2, deco_mgr_req, 0, NULL};
static const struct wl_message deco_req[] = {{"destroy", "", t_null}, {"unset_mode", "", t_null}, {"set_mode", "u", t_null}};
static const struct wl_message deco_ev[] = {{"configure", "u", t_null}};
static const struct wl_interface deco_iface = {"zxdg_toplevel_decoration_v1", 1, 3, deco_req, 1, deco_ev};

enum { WM_PONG = 3, WM_GET_SURFACE = 2, XS_GET_TOPLEVEL = 1, XS_ACK = 4, XS_DESTROY = 0,
       TL_DESTROY = 0, TL_TITLE = 2, TL_APP_ID = 3, TL_FULLSCREEN = 11, TL_UNFULLSCREEN = 12,
       DM_GET = 1, DECO_DESTROY = 0, DECO_SET_MODE = 2 };

/* ---- State ---- */
typedef struct Buffer {
    struct wl_buffer *buffer;
    uint32_t *data;
    size_t size;
    int width, height, busy;
} Buffer;

struct UppWlWindow {
    uint64_t id;
    struct wl_surface *surface;
    struct wl_proxy *xdg_surface, *toplevel, *deco;
    Buffer buffers[2];
    int configured, width, height, want_width, want_height;
    int external; /* a Vulkan swapchain owns the surface's buffers */
    uint32_t fill;
    uint32_t *image; /* last presented frame, scaled 1:1, or NULL */
    int image_width, image_height;
    struct UppWlWindow *next;
};

static struct {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_compositor *compositor;
    struct wl_shm *shm;
    struct wl_seat *seat;
    struct wl_pointer *pointer;
    struct wl_keyboard *keyboard;
    struct wl_proxy *wm_base, *deco_mgr;
    struct xkb_context *xkb;
    struct xkb_keymap *keymap;
    struct xkb_state *xkb_state;
    UppWlCallback callback;
    UppWlWindow *windows, *pointer_focus, *keyboard_focus;
    pthread_mutex_t lock;
    int timer;
    uint32_t repeat_key, repeat_utf32;
    int32_t repeat_rate, repeat_delay;
    double px, py;
    int wheel_v, wheel_h;
} g = {.lock = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP, .timer = -1, .repeat_rate = 25, .repeat_delay = 400};

static void emit(UppWlWindow *w, uint32_t kind, int a, int b, int c, uint32_t code, uint32_t utf32) {
    if (!w || !g.callback) return;
    uint32_t mods = 0;
    if (g.xkb_state) {
        if (xkb_state_mod_name_is_active(g.xkb_state, XKB_MOD_NAME_SHIFT, XKB_STATE_MODS_EFFECTIVE) > 0) mods |= UPP_MOD_SHIFT;
        if (xkb_state_mod_name_is_active(g.xkb_state, XKB_MOD_NAME_CTRL, XKB_STATE_MODS_EFFECTIVE) > 0) mods |= UPP_MOD_CTRL;
        if (xkb_state_mod_name_is_active(g.xkb_state, XKB_MOD_NAME_ALT, XKB_STATE_MODS_EFFECTIVE) > 0) mods |= UPP_MOD_ALT;
        if (xkb_state_mod_name_is_active(g.xkb_state, XKB_MOD_NAME_CAPS, XKB_STATE_MODS_LOCKED) > 0) mods |= UPP_MOD_CAPS;
        if (xkb_state_mod_name_is_active(g.xkb_state, XKB_MOD_NAME_NUM, XKB_STATE_MODS_LOCKED) > 0) mods |= UPP_MOD_NUM;
    }
    UppWlEvent e = {kind, w->id, a, b, c, code, utf32, mods};
    g.callback(&e);
}

static UppWlWindow *by_surface(struct wl_surface *s) {
    for (UppWlWindow *w = g.windows; w; w = w->next)
        if (w->surface == s) return w;
    return NULL;
}

/* ---- Buffers ---- */
static void on_buffer_release(void *data, struct wl_buffer *b) {
    (void)b;
    ((Buffer *)data)->busy = 0;
}
static const struct wl_buffer_listener buffer_listener = {.release = on_buffer_release};

static void free_buffer(Buffer *b) {
    if (b->buffer) wl_buffer_destroy(b->buffer);
    if (b->data) munmap(b->data, b->size);
    memset(b, 0, sizeof *b);
}

static int alloc_buffer(Buffer *b, int width, int height) {
    free_buffer(b);
    size_t stride = (size_t)width * 4, size = stride * (size_t)height;
    int fd = memfd_create("upp-window", MFD_CLOEXEC);
    if (fd < 0) return -1;
    if (ftruncate(fd, (off_t)size) < 0) { close(fd); return -1; }
    void *data = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (data == MAP_FAILED) { close(fd); return -1; }
    struct wl_shm_pool *pool = wl_shm_create_pool(g.shm, fd, (int32_t)size);
    b->buffer = wl_shm_pool_create_buffer(pool, 0, width, height, (int32_t)stride, WL_SHM_FORMAT_XRGB8888);
    wl_shm_pool_destroy(pool);
    close(fd);
    wl_buffer_add_listener(b->buffer, &buffer_listener, b);
    b->data = data;
    b->size = size;
    b->width = width;
    b->height = height;
    return 0;
}

/* Draws the last frame (or the fill colour) and commits. Called with g.lock held. */
static void redraw(UppWlWindow *w) {
    if (w->external) return;
    if (!w->configured || w->width <= 0 || w->height <= 0) return;
    Buffer *b = !w->buffers[0].busy ? &w->buffers[0] : !w->buffers[1].busy ? &w->buffers[1] : NULL;
    if (!b) return; /* both in use: the compositor releases one before the next frame */
    if ((b->width != w->width || b->height != w->height) && alloc_buffer(b, w->width, w->height) < 0) return;
    for (int y = 0; y < w->height; y++) {
        uint32_t *row = b->data + (size_t)y * (size_t)w->width;
        int copied = 0;
        if (w->image && y < w->image_height) {
            copied = w->image_width < w->width ? w->image_width : w->width;
            memcpy(row, w->image + (size_t)y * (size_t)w->image_width, (size_t)copied * 4);
        }
        for (int x = copied; x < w->width; x++) row[x] = w->fill;
    }
    wl_surface_attach(w->surface, b->buffer, 0, 0);
    wl_surface_damage(w->surface, 0, 0, w->width, w->height);
    wl_surface_commit(w->surface);
    b->busy = 1;
    wl_display_flush(g.display);
}

/* ---- xdg ---- */
static void on_ping(void *data, struct wl_proxy *base, uint32_t serial) {
    (void)data;
    wl_proxy_marshal(base, WM_PONG, serial);
}
static const struct { void (*ping)(void *, struct wl_proxy *, uint32_t); } wm_base_listener = {on_ping};

static void on_xdg_configure(void *data, struct wl_proxy *xs, uint32_t serial) {
    UppWlWindow *w = data;
    wl_proxy_marshal(xs, XS_ACK, serial);
    w->configured = 1;
    redraw(w);
}
static const struct { void (*configure)(void *, struct wl_proxy *, uint32_t); } xdg_surface_listener = {on_xdg_configure};

static void on_toplevel_configure(void *data, struct wl_proxy *t, int32_t width, int32_t height, struct wl_array *states) {
    (void)t;
    UppWlWindow *w = data;
    int flags = 0;
    uint32_t *s;
    wl_array_for_each(s, states) {
        if (*s == 1) flags |= 1;      /* maximized */
        else if (*s == 2) flags |= 2; /* fullscreen */
        else if (*s == 4) flags |= 4; /* activated */
    }
    /* Zero means the client chooses: keep the size the guest asked for. */
    w->width = width > 0 ? width : w->want_width;
    w->height = height > 0 ? height : w->want_height;
    emit(w, UPP_WL_CONFIGURE, w->width, w->height, flags, 0, 0);
}
static void on_toplevel_close(void *data, struct wl_proxy *t) {
    (void)t;
    emit(data, UPP_WL_CLOSE, 0, 0, 0, 0, 0);
}
static const struct {
    void (*configure)(void *, struct wl_proxy *, int32_t, int32_t, struct wl_array *);
    void (*close)(void *, struct wl_proxy *);
} toplevel_listener = {on_toplevel_configure, on_toplevel_close};

/* ---- Pointer ---- */
static void on_ptr_enter(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s, wl_fixed_t x, wl_fixed_t y) {
    (void)d; (void)p; (void)serial;
    g.pointer_focus = by_surface(s);
    g.px = wl_fixed_to_double(x);
    g.py = wl_fixed_to_double(y);
    emit(g.pointer_focus, UPP_WL_MOTION, (int)g.px, (int)g.py, 0, 0, 0);
}
static void on_ptr_leave(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s) {
    (void)d; (void)p; (void)serial; (void)s;
    emit(g.pointer_focus, UPP_WL_LEAVE, 0, 0, 0, 0, 0);
    g.pointer_focus = NULL;
}
static void on_ptr_motion(void *d, struct wl_pointer *p, uint32_t time, wl_fixed_t x, wl_fixed_t y) {
    (void)d; (void)p; (void)time;
    g.px = wl_fixed_to_double(x);
    g.py = wl_fixed_to_double(y);
    emit(g.pointer_focus, UPP_WL_MOTION, (int)g.px, (int)g.py, 0, 0, 0);
}
static void on_ptr_button(void *d, struct wl_pointer *p, uint32_t serial, uint32_t time, uint32_t button, uint32_t state) {
    (void)d; (void)p; (void)serial; (void)time;
    emit(g.pointer_focus, UPP_WL_BUTTON, state == WL_POINTER_BUTTON_STATE_PRESSED, (int)g.px, (int)g.py, button, 0);
}
static void on_ptr_axis(void *d, struct wl_pointer *p, uint32_t time, uint32_t axis, wl_fixed_t value) {
    (void)d; (void)p; (void)time;
    /* 10 surface units per notch is the libinput convention; Windows uses 120 per notch,
       positive away from the user, the opposite sign of Wayland's vertical axis. */
    int delta = (int)(wl_fixed_to_double(value) * 12.0);
    if (axis == WL_POINTER_AXIS_VERTICAL_SCROLL) g.wheel_v -= delta;
    else g.wheel_h += delta;
}
static void on_ptr_frame(void *d, struct wl_pointer *p) {
    (void)d; (void)p;
    if (g.wheel_v || g.wheel_h) emit(g.pointer_focus, UPP_WL_WHEEL, g.wheel_v, g.wheel_h, 0, 0, 0);
    g.wheel_v = g.wheel_h = 0;
}
static void on_ptr_axis_source(void *d, struct wl_pointer *p, uint32_t s) { (void)d; (void)p; (void)s; }
static void on_ptr_axis_stop(void *d, struct wl_pointer *p, uint32_t t, uint32_t a) { (void)d; (void)p; (void)t; (void)a; }
static void on_ptr_axis_discrete(void *d, struct wl_pointer *p, uint32_t a, int32_t v) { (void)d; (void)p; (void)a; (void)v; }
/* Bound at version 5 or lower, so newer events (axis_value120, ...) never arrive. */
static const struct wl_pointer_listener pointer_listener = {
    .enter = on_ptr_enter, .leave = on_ptr_leave, .motion = on_ptr_motion, .button = on_ptr_button,
    .axis = on_ptr_axis, .frame = on_ptr_frame, .axis_source = on_ptr_axis_source,
    .axis_stop = on_ptr_axis_stop, .axis_discrete = on_ptr_axis_discrete};

/* ---- Keyboard ---- */
static void stop_repeat(void) {
    struct itimerspec off = {0};
    g.repeat_key = 0;
    if (g.timer >= 0) timerfd_settime(g.timer, 0, &off, NULL);
}
static void on_kb_keymap(void *d, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size) {
    (void)d; (void)k;
    if (format != WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1) { close(fd); return; }
    char *text = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    if (text == MAP_FAILED) return;
    struct xkb_keymap *map = xkb_keymap_new_from_string(g.xkb, text, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_COMPILE_NO_FLAGS);
    munmap(text, size);
    if (!map) return;
    if (g.xkb_state) xkb_state_unref(g.xkb_state);
    if (g.keymap) xkb_keymap_unref(g.keymap);
    g.keymap = map;
    g.xkb_state = xkb_state_new(map);
}
static void on_kb_enter(void *d, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s, struct wl_array *keys) {
    (void)d; (void)k; (void)serial; (void)keys;
    g.keyboard_focus = by_surface(s);
    emit(g.keyboard_focus, UPP_WL_FOCUS, 1, 0, 0, 0, 0);
}
static void on_kb_leave(void *d, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s) {
    (void)d; (void)k; (void)serial; (void)s;
    stop_repeat();
    emit(g.keyboard_focus, UPP_WL_FOCUS, 0, 0, 0, 0, 0);
    g.keyboard_focus = NULL;
}
static void on_kb_key(void *d, struct wl_keyboard *k, uint32_t serial, uint32_t time, uint32_t key, uint32_t state) {
    (void)d; (void)k; (void)serial; (void)time;
    int pressed = state == WL_KEYBOARD_KEY_STATE_PRESSED;
    uint32_t utf32 = pressed && g.xkb_state ? xkb_state_key_get_utf32(g.xkb_state, key + 8) : 0;
    emit(g.keyboard_focus, UPP_WL_KEY, pressed, 0, 0, key, utf32);
    if (pressed && g.keymap && xkb_keymap_key_repeats(g.keymap, key + 8) && g.repeat_rate > 0 && g.timer >= 0) {
        g.repeat_key = key;
        g.repeat_utf32 = utf32;
        long interval = 1000000000L / g.repeat_rate;
        struct itimerspec t = {{interval / 1000000000L, interval % 1000000000L},
                               {g.repeat_delay / 1000, (long)(g.repeat_delay % 1000) * 1000000L}};
        timerfd_settime(g.timer, 0, &t, NULL);
    } else if (!pressed && key == g.repeat_key) {
        stop_repeat();
    }
}
static void on_kb_mods(void *d, struct wl_keyboard *k, uint32_t serial, uint32_t dep, uint32_t lat, uint32_t lock, uint32_t group) {
    (void)d; (void)k; (void)serial;
    if (g.xkb_state) xkb_state_update_mask(g.xkb_state, dep, lat, lock, 0, 0, group);
}
static void on_kb_repeat(void *d, struct wl_keyboard *k, int32_t rate, int32_t delay) {
    (void)d; (void)k;
    g.repeat_rate = rate;
    g.repeat_delay = delay;
}
static const struct wl_keyboard_listener keyboard_listener = {
    .keymap = on_kb_keymap, .enter = on_kb_enter, .leave = on_kb_leave, .key = on_kb_key,
    .modifiers = on_kb_mods, .repeat_info = on_kb_repeat};

/* ---- Seat and registry ---- */
static void on_seat_caps(void *d, struct wl_seat *seat, uint32_t caps) {
    (void)d;
    if ((caps & WL_SEAT_CAPABILITY_POINTER) && !g.pointer) {
        g.pointer = wl_seat_get_pointer(seat);
        wl_pointer_add_listener(g.pointer, &pointer_listener, NULL);
    }
    if ((caps & WL_SEAT_CAPABILITY_KEYBOARD) && !g.keyboard) {
        g.keyboard = wl_seat_get_keyboard(seat);
        wl_keyboard_add_listener(g.keyboard, &keyboard_listener, NULL);
    }
}
static void on_seat_name(void *d, struct wl_seat *s, const char *n) { (void)d; (void)s; (void)n; }
static const struct wl_seat_listener seat_listener = {.capabilities = on_seat_caps, .name = on_seat_name};

static uint32_t min_u32(uint32_t a, uint32_t b) { return a < b ? a : b; }
static void on_global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t version) {
    (void)d;
    if (!strcmp(iface, "wl_compositor")) g.compositor = wl_registry_bind(r, name, &wl_compositor_interface, min_u32(version, 4));
    else if (!strcmp(iface, "wl_shm")) g.shm = wl_registry_bind(r, name, &wl_shm_interface, 1);
    else if (!strcmp(iface, "wl_seat") && !g.seat) {
        g.seat = wl_registry_bind(r, name, &wl_seat_interface, min_u32(version, 5));
        wl_seat_add_listener(g.seat, &seat_listener, NULL);
    } else if (!strcmp(iface, "xdg_wm_base")) {
        g.wm_base = wl_registry_bind(r, name, &wm_base_iface, min_u32(version, 2));
        wl_proxy_add_listener(g.wm_base, (void (**)(void))&wm_base_listener, NULL);
    } else if (!strcmp(iface, "zxdg_decoration_manager_v1")) {
        g.deco_mgr = wl_registry_bind(r, name, &deco_mgr_iface, 1);
    }
}
static void on_global_remove(void *d, struct wl_registry *r, uint32_t name) { (void)d; (void)r; (void)name; }
static const struct wl_registry_listener registry_listener = {.global = on_global, .global_remove = on_global_remove};

/* ---- Dispatch thread ---- */
static void *dispatch(void *arg) {
    (void)arg;
    struct pollfd fds[2] = {{wl_display_get_fd(g.display), POLLIN, 0}, {g.timer, POLLIN, 0}};
    for (;;) {
        pthread_mutex_lock(&g.lock);
        while (wl_display_prepare_read(g.display) != 0) wl_display_dispatch_pending(g.display);
        wl_display_flush(g.display);
        pthread_mutex_unlock(&g.lock);
        if (poll(fds, 2, -1) < 0 && errno != EINTR) { wl_display_cancel_read(g.display); break; }
        if (fds[0].revents & POLLIN) {
            if (wl_display_read_events(g.display) < 0) break;
        } else {
            wl_display_cancel_read(g.display);
        }
        if (fds[0].revents & (POLLERR | POLLHUP)) break;
        pthread_mutex_lock(&g.lock);
        if (fds[1].revents & POLLIN) {
            uint64_t ticks;
            if (read(g.timer, &ticks, sizeof ticks) == sizeof ticks && g.repeat_key)
                for (uint64_t i = 0; i < ticks && i < 8; i++)
                    emit(g.keyboard_focus, UPP_WL_KEY, 1, 1, 0, g.repeat_key, g.repeat_utf32);
        }
        wl_display_dispatch_pending(g.display);
        pthread_mutex_unlock(&g.lock);
    }
    fprintf(stderr, "[upp] Wayland connection closed\n");
    return NULL;
}

int upp_wl_connect(UppWlCallback callback) {
    g.display = wl_display_connect(NULL);
    if (!g.display) return -1;
    g.callback = callback;
    g.xkb = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    g.timer = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC | TFD_NONBLOCK);
    g.registry = wl_display_get_registry(g.display);
    wl_registry_add_listener(g.registry, &registry_listener, NULL);
    wl_display_roundtrip(g.display); /* globals */
    wl_display_roundtrip(g.display); /* seat capabilities and keymap */
    if (!g.compositor || !g.shm || !g.wm_base) {
        fprintf(stderr, "[upp] Wayland compositor lacks wl_compositor, wl_shm or xdg_wm_base\n");
        wl_display_disconnect(g.display);
        g.display = NULL;
        return -2;
    }
    pthread_t thread;
    if (pthread_create(&thread, NULL, dispatch, NULL) != 0) return -3;
    pthread_detach(thread);
    return 0;
}

UppWlWindow *upp_wl_create(uint64_t id, const char *title, int width, int height, uint32_t fill) {
    UppWlWindow *w = calloc(1, sizeof *w);
    if (!w) return NULL;
    w->id = id;
    w->fill = fill;
    w->want_width = width > 0 ? width : 800;
    w->want_height = height > 0 ? height : 600;
    pthread_mutex_lock(&g.lock);
    w->surface = wl_compositor_create_surface(g.compositor);
    w->xdg_surface = wl_proxy_marshal_constructor(g.wm_base, WM_GET_SURFACE, &xdg_surface_iface, NULL, w->surface);
    wl_proxy_add_listener(w->xdg_surface, (void (**)(void))&xdg_surface_listener, w);
    w->toplevel = wl_proxy_marshal_constructor(w->xdg_surface, XS_GET_TOPLEVEL, &xdg_toplevel_iface, NULL);
    wl_proxy_add_listener(w->toplevel, (void (**)(void))&toplevel_listener, w);
    wl_proxy_marshal(w->toplevel, TL_TITLE, title ? title : "");
    wl_proxy_marshal(w->toplevel, TL_APP_ID, "upp");
    if (g.deco_mgr) {
        w->deco = wl_proxy_marshal_constructor(g.deco_mgr, DM_GET, &deco_iface, NULL, w->toplevel);
        wl_proxy_marshal(w->deco, DECO_SET_MODE, 2u); /* server side */
    }
    w->next = g.windows;
    g.windows = w;
    wl_surface_commit(w->surface);
    wl_display_flush(g.display);
    pthread_mutex_unlock(&g.lock);
    return w;
}

void upp_wl_set_title(UppWlWindow *w, const char *title) {
    pthread_mutex_lock(&g.lock);
    wl_proxy_marshal(w->toplevel, TL_TITLE, title ? title : "");
    wl_display_flush(g.display);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_set_fullscreen(UppWlWindow *w, int on) {
    pthread_mutex_lock(&g.lock);
    if (on) wl_proxy_marshal(w->toplevel, TL_FULLSCREEN, NULL);
    else wl_proxy_marshal(w->toplevel, TL_UNFULLSCREEN);
    wl_display_flush(g.display);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_resize(UppWlWindow *w, int width, int height) {
    if (width <= 0 || height <= 0) return;
    pthread_mutex_lock(&g.lock);
    w->want_width = w->width = width;
    w->want_height = w->height = height;
    redraw(w);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_present(UppWlWindow *w, const uint32_t *pixels, int width, int height, int stride) {
    if (width <= 0 || height <= 0 || stride < width * 4) return;
    pthread_mutex_lock(&g.lock);
    if (w->image_width != width || w->image_height != height) {
        free(w->image);
        w->image = malloc((size_t)width * (size_t)height * 4);
        w->image_width = w->image ? width : 0;
        w->image_height = w->image ? height : 0;
    }
    if (w->image)
        for (int y = 0; y < height; y++)
            memcpy(w->image + (size_t)y * (size_t)width, (const char *)pixels + (size_t)y * (size_t)stride, (size_t)width * 4);
    redraw(w);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_native(UppWlWindow *w, void **display, void **surface) {
    *display = g.display;
    *surface = w->surface;
}

void upp_wl_set_external(UppWlWindow *w, int on) {
    pthread_mutex_lock(&g.lock);
    w->external = on;
    if (!on) redraw(w);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_destroy(UppWlWindow *w) {
    pthread_mutex_lock(&g.lock);
    for (UppWlWindow **p = &g.windows; *p; p = &(*p)->next)
        if (*p == w) { *p = w->next; break; }
    if (g.pointer_focus == w) g.pointer_focus = NULL;
    if (g.keyboard_focus == w) { g.keyboard_focus = NULL; stop_repeat(); }
    if (w->deco) wl_proxy_marshal(w->deco, DECO_DESTROY), wl_proxy_destroy(w->deco);
    wl_proxy_marshal(w->toplevel, TL_DESTROY);
    wl_proxy_destroy(w->toplevel);
    wl_proxy_marshal(w->xdg_surface, XS_DESTROY);
    wl_proxy_destroy(w->xdg_surface);
    wl_surface_destroy(w->surface);
    free_buffer(&w->buffers[0]);
    free_buffer(&w->buffers[1]);
    free(w->image);
    wl_display_flush(g.display);
    pthread_mutex_unlock(&g.lock);
    free(w);
}
