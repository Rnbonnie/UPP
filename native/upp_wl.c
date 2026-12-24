/* Wayland backend for guest windows: xdg-shell toplevels with shared-memory buffers,
   pointer and xkbcommon keyboard.
   Decorations: server-side through xdg-decoration when the compositor offers it (KDE,
   wlroots); otherwise a client-side titlebar and resize border on a subsurface placed
   below the window (GNOME, weston), so the window's own surface stays free for a
   swapchain. Tiling desktops get no titlebar.
   Cursors: wp_cursor_shape_v1 when available, else the XCURSOR theme via wayland-cursor.
   The stable xdg-shell wire descriptors are written out below (no wayland-scanner). */
#define _GNU_SOURCE
#include "upp_wl.h"

#include <ctype.h>
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/timerfd.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include <wayland-cursor.h>
#include <xkbcommon/xkbcommon.h>

/* ---- xdg-shell, xdg-decoration and cursor-shape descriptors ---- */
static const struct wl_interface xdg_surface_iface, xdg_toplevel_iface, deco_iface, shape_device_iface;
static const struct wl_interface *t_null[4] = {NULL, NULL, NULL, NULL};
static const struct wl_interface *t_get_surface[] = {&xdg_surface_iface, &wl_surface_interface};
static const struct wl_interface *t_get_toplevel[] = {&xdg_toplevel_iface};
static const struct wl_interface *t_parent[] = {&xdg_toplevel_iface};
static const struct wl_interface *t_menu[] = {&wl_seat_interface, NULL, NULL, NULL};
static const struct wl_interface *t_move[] = {&wl_seat_interface, NULL};
static const struct wl_interface *t_resize[] = {&wl_seat_interface, NULL, NULL};
static const struct wl_interface *t_fullscreen[] = {&wl_output_interface};
static const struct wl_interface *t_get_deco[] = {&deco_iface, &xdg_toplevel_iface};
static const struct wl_interface *t_get_shape[] = {&shape_device_iface, &wl_pointer_interface};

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

static const struct wl_message shape_mgr_req[] = {{"destroy", "", t_null}, {"get_pointer", "no", t_get_shape}};
static const struct wl_interface shape_mgr_iface = {"wp_cursor_shape_manager_v1", 1, 2, shape_mgr_req, 0, NULL};
static const struct wl_message shape_dev_req[] = {{"destroy", "", t_null}, {"set_shape", "uu", t_null}};
static const struct wl_interface shape_device_iface = {"wp_cursor_shape_device_v1", 1, 2, shape_dev_req, 0, NULL};

enum { WM_PONG = 3, WM_GET_SURFACE = 2, XS_GET_TOPLEVEL = 1, XS_GEOMETRY = 3, XS_ACK = 4, XS_DESTROY = 0,
       TL_DESTROY = 0, TL_TITLE = 2, TL_APP_ID = 3, TL_MENU = 4, TL_MOVE = 5, TL_RESIZE = 6,
       TL_MAXIMIZE = 9, TL_UNMAXIMIZE = 10, TL_FULLSCREEN = 11, TL_UNFULLSCREEN = 12, TL_MINIMIZE = 13,
       DM_GET = 1, DECO_DESTROY = 0, DECO_SET_MODE = 2, SHAPE_GET_POINTER = 1, SHAPE_SET = 1 };

/* wp_cursor_shape_device_v1.shape and the matching XCursor names. */
enum { CUR_DEFAULT, CUR_N, CUR_S, CUR_W, CUR_E, CUR_NW, CUR_NE, CUR_SW, CUR_SE, CUR_COUNT };
static const uint32_t SHAPES[CUR_COUNT] = {1, 19, 22, 25, 18, 21, 20, 24, 23};
static const char *const XCURSORS[CUR_COUNT][2] = {
    {"default", "left_ptr"}, {"n-resize", "top_side"}, {"s-resize", "bottom_side"},
    {"w-resize", "left_side"}, {"e-resize", "right_side"}, {"nw-resize", "top_left_corner"},
    {"ne-resize", "top_right_corner"}, {"sw-resize", "bottom_left_corner"}, {"se-resize", "bottom_right_corner"}};

/* Client-side decoration geometry: titlebar height and invisible resize margin. */
enum { BAR = 30, EDGE = 8 };
enum { HIT_CLIENT, HIT_TITLE, HIT_CLOSE, HIT_MAXIMIZE, HIT_MINIMIZE, HIT_EDGE };

/* ---- State ---- */
typedef struct Buffer {
    struct wl_buffer *buffer;
    uint32_t *data;
    size_t size;
    int width, height, busy;
} Buffer;

typedef struct Frame {
    struct wl_surface *surface;
    struct wl_subsurface *sub;
    Buffer buffers[2];
    int hover, pressed;
} Frame;

struct UppWlWindow {
    uint64_t id;
    struct wl_surface *surface;
    struct wl_proxy *xdg_surface, *toplevel, *deco;
    Buffer buffers[2];
    int configured, width, height, want_width, want_height;
    int external; /* a Vulkan swapchain owns the surface's buffers */
    int csd, activated, maximized, fullscreen;
    char title[128];
    Frame frame;
    uint32_t fill;
    uint32_t *image; /* last presented frame, or NULL */
    int image_width, image_height;
    struct UppWlWindow *next;
};

static struct {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_compositor *compositor;
    struct wl_subcompositor *subcompositor;
    struct wl_shm *shm;
    struct wl_seat *seat;
    struct wl_pointer *pointer;
    struct wl_keyboard *keyboard;
    struct wl_proxy *wm_base, *deco_mgr, *shape_mgr, *shape_device;
    uint32_t seat_version;
    struct wl_cursor_theme *cursor_theme;
    struct wl_surface *cursor_surface;
    struct xkb_context *xkb;
    struct xkb_keymap *keymap;
    struct xkb_state *xkb_state;
    UppWlCallback callback;
    UppWlWindow *windows, *pointer_focus, *frame_focus, *keyboard_focus;
    pthread_mutex_t lock;
    int timer, csd_allowed, cursor_hidden, cursor;
    uint32_t enter_serial, repeat_key, repeat_utf32, last_title_click;
    int32_t repeat_rate, repeat_delay;
    double px, py;
    int wheel_v, wheel_h;
} g = {.lock = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP, .timer = -1, .repeat_rate = 25,
       .repeat_delay = 400, .cursor = -1};

static uint32_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint32_t)(ts.tv_sec * 1000 + ts.tv_nsec / 1000000);
}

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
static UppWlWindow *by_frame(struct wl_surface *s) {
    for (UppWlWindow *w = g.windows; w; w = w->next)
        if (w->frame.surface && w->frame.surface == s) return w;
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

static int alloc_buffer(Buffer *b, int width, int height, uint32_t format) {
    free_buffer(b);
    size_t stride = (size_t)width * 4, size = stride * (size_t)height;
    int fd = memfd_create("upp-window", MFD_CLOEXEC);
    if (fd < 0) return -1;
    if (ftruncate(fd, (off_t)size) < 0) { close(fd); return -1; }
    void *data = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (data == MAP_FAILED) { close(fd); return -1; }
    struct wl_shm_pool *pool = wl_shm_create_pool(g.shm, fd, (int32_t)size);
    b->buffer = wl_shm_pool_create_buffer(pool, 0, width, height, (int32_t)stride, format);
    wl_shm_pool_destroy(pool);
    close(fd);
    wl_buffer_add_listener(b->buffer, &buffer_listener, b);
    b->data = data;
    b->size = size;
    b->width = width;
    b->height = height;
    return 0;
}

/* A free buffer of the given size, or NULL while the compositor holds both. */
static Buffer *acquire(Buffer pair[2], int width, int height, uint32_t format) {
    Buffer *b = !pair[0].busy ? &pair[0] : !pair[1].busy ? &pair[1] : NULL;
    if (!b) return NULL;
    if ((b->width != width || b->height != height) && alloc_buffer(b, width, height, format) < 0) return NULL;
    return b;
}

/* ---- Client-side decorations ---- */
/* 5x7 glyphs for the title, one byte per row, bit 4 leftmost. Unknown characters are blank. */
static const char FONT_CHARS[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-:()/_";
static const uint8_t FONT[][7] = {
    {14,17,17,31,17,17,17},{30,17,17,30,17,17,30},{14,17,16,16,16,17,14},{30,17,17,17,17,17,30},
    {31,16,16,30,16,16,31},{31,16,16,30,16,16,16},{14,17,16,23,17,17,15},{17,17,17,31,17,17,17},
    {14,4,4,4,4,4,14},{7,2,2,2,18,18,12},{17,18,20,24,20,18,17},{16,16,16,16,16,16,31},
    {17,27,21,21,17,17,17},{17,25,21,19,17,17,17},{14,17,17,17,17,17,14},{30,17,17,30,16,16,16},
    {14,17,17,17,21,18,13},{30,17,17,30,20,18,17},{15,16,16,14,1,1,30},{31,4,4,4,4,4,4},
    {17,17,17,17,17,17,14},{17,17,17,17,17,10,4},{17,17,17,21,21,27,17},{17,17,10,4,10,17,17},
    {17,17,10,4,4,4,4},{31,1,2,4,8,16,31},{14,17,19,21,25,17,14},{4,12,4,4,4,4,14},
    {14,17,1,2,4,8,31},{31,2,4,2,1,17,14},{2,6,10,18,31,2,2},{31,16,30,1,1,17,14},
    {6,8,16,30,17,17,14},{31,1,2,4,8,8,8},{14,17,17,14,17,17,14},{14,17,17,15,1,2,12},
    {0,0,0,0,0,12,12},{0,0,0,31,0,0,0},{0,12,12,0,12,12,0},{2,4,8,8,8,4,2},{8,4,2,2,2,4,8},
    {1,1,2,4,8,16,16},{0,0,0,0,0,0,31}};

static void rect(Buffer *b, int x, int y, int w, int h, uint32_t argb) {
    for (int j = y < 0 ? 0 : y; j < y + h && j < b->height; j++)
        for (int i = x < 0 ? 0 : x; i < x + w && i < b->width; i++)
            b->data[(size_t)j * (size_t)b->width + (size_t)i] = argb;
}

static void text(Buffer *b, int x, int y, int max_x, const char *s, uint32_t argb) {
    for (; *s && x + 10 <= max_x; s++, x += 12) {
        const char *at = strchr(FONT_CHARS, toupper((unsigned char)*s));
        if (!at || !*s) continue;
        const uint8_t *rows = FONT[at - FONT_CHARS];
        for (int r = 0; r < 7; r++)
            for (int c = 0; c < 5; c++)
                if (rows[r] >> (4 - c) & 1) rect(b, x + c * 2, y + r * 2, 2, 2, argb);
    }
}

/* Classifies a point in window coordinates: the client area starts at (0,0), the bar is above it. */
static int hit(UppWlWindow *w, int x, int y, uint32_t *edge) {
    *edge = 0;
    if (x < 0) *edge |= 4;
    if (x >= w->width) *edge |= 8;
    if (y < -BAR) *edge |= 1;
    if (y >= w->height) *edge |= 2;
    if (*edge) return HIT_EDGE;
    if (y >= 0) return HIT_CLIENT;
    int from_right = w->width - 1 - x;
    if (from_right < BAR) return HIT_CLOSE;
    if (from_right < 2 * BAR) return HIT_MAXIMIZE;
    if (from_right < 3 * BAR) return HIT_MINIMIZE;
    return HIT_TITLE;
}

static int frame_visible(UppWlWindow *w) { return w->csd && !w->fullscreen && w->frame.surface; }

static void draw_frame(UppWlWindow *w) {
    Frame *f = &w->frame;
    if (!f->surface) return;
    if (!frame_visible(w) || w->width <= 0 || w->height <= 0) {
        wl_surface_attach(f->surface, NULL, 0, 0);
        wl_surface_commit(f->surface);
        return;
    }
    int fw = w->width + 2 * EDGE, fh = w->height + BAR + 2 * EDGE;
    Buffer *b = acquire(f->buffers, fw, fh, WL_SHM_FORMAT_ARGB8888);
    if (!b) return;
    memset(b->data, 0, b->size); /* transparent resize margin */
    uint32_t bar = w->activated ? 0xff2d2d30 : 0xff45454a, ink = w->activated ? 0xffffffff : 0xffb0b0b0;
    rect(b, EDGE - 1, EDGE - 1, w->width + 2, w->height + BAR + 2, 0xff1a1a1a); /* 1px border */
    rect(b, EDGE, EDGE, w->width, BAR, bar);
    int right = EDGE + w->width;
    const int buttons[3] = {HIT_CLOSE, HIT_MAXIMIZE, HIT_MINIMIZE};
    for (int i = 0; i < 3; i++) {
        int x = right - (i + 1) * BAR, y = EDGE;
        if (f->hover == buttons[i]) rect(b, x, y, BAR, BAR, buttons[i] == HIT_CLOSE ? 0xffc42b1c : 0xff5a5a60);
        int cx = x + BAR / 2, cy = y + BAR / 2;
        if (buttons[i] == HIT_CLOSE)
            for (int d = -5; d <= 5; d++) { rect(b, cx + d, cy + d, 2, 2, ink); rect(b, cx + d, cy - d, 2, 2, ink); }
        else if (buttons[i] == HIT_MAXIMIZE) {
            rect(b, cx - 5, cy - 5, 11, 2, ink); rect(b, cx - 5, cy + 4, 11, 2, ink);
            rect(b, cx - 5, cy - 5, 2, 11, ink); rect(b, cx + 4, cy - 5, 2, 11, ink);
        } else
            rect(b, cx - 5, cy + 3, 11, 2, ink);
    }
    text(b, EDGE + 10, EDGE + (BAR - 14) / 2, right - 3 * BAR - 4, w->title, ink);
    wl_surface_attach(f->surface, b->buffer, 0, 0);
    wl_surface_damage(f->surface, 0, 0, fw, fh);
    wl_surface_commit(f->surface);
    b->busy = 1;
}

/* The window geometry excludes the invisible margin but includes the titlebar. */
static void update_geometry(UppWlWindow *w) {
    if (frame_visible(w))
        wl_proxy_marshal(w->xdg_surface, XS_GEOMETRY, 0, -BAR, w->width, w->height + BAR);
    else
        wl_proxy_marshal(w->xdg_surface, XS_GEOMETRY, 0, 0, w->width, w->height);
}

static void enable_csd(UppWlWindow *w) {
    if (w->frame.surface || !g.subcompositor || !g.csd_allowed) return;
    w->csd = 1;
    w->frame.surface = wl_compositor_create_surface(g.compositor);
    w->frame.sub = wl_subcompositor_get_subsurface(g.subcompositor, w->frame.surface, w->surface);
    wl_subsurface_set_position(w->frame.sub, -EDGE, -EDGE - BAR);
    wl_subsurface_place_below(w->frame.sub, w->surface);
    wl_subsurface_set_desync(w->frame.sub);
}

/* Draws the last frame (or the fill colour) and commits. Called with g.lock held. */
static void redraw(UppWlWindow *w) {
    if (!w->configured || w->width <= 0 || w->height <= 0) return;
    draw_frame(w);
    update_geometry(w);
    if (w->external) {
        /* The swapchain commits buffers; geometry and subsurface state still need a commit. */
        wl_surface_commit(w->surface);
        wl_display_flush(g.display);
        return;
    }
    Buffer *b = acquire(w->buffers, w->width, w->height, WL_SHM_FORMAT_XRGB8888);
    if (!b) return; /* both in use: the compositor releases one before the next frame */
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

/* ---- Cursor ---- */
static void apply_cursor(int which) {
    if (!g.pointer) return;
    g.cursor = which;
    if (which < 0) { /* hidden over the client area */
        wl_pointer_set_cursor(g.pointer, g.enter_serial, NULL, 0, 0);
        return;
    }
    if (g.shape_device) {
        wl_proxy_marshal(g.shape_device, SHAPE_SET, g.enter_serial, SHAPES[which]);
        return;
    }
    if (!g.cursor_theme) {
        const char *size = getenv("XCURSOR_SIZE");
        int px = size && atoi(size) > 0 ? atoi(size) : 24;
        g.cursor_theme = wl_cursor_theme_load(getenv("XCURSOR_THEME"), px, g.shm);
        g.cursor_surface = wl_compositor_create_surface(g.compositor);
    }
    struct wl_cursor *c = NULL;
    for (int i = 0; i < 2 && !c && g.cursor_theme; i++) c = wl_cursor_theme_get_cursor(g.cursor_theme, XCURSORS[which][i]);
    if (!c && g.cursor_theme) c = wl_cursor_theme_get_cursor(g.cursor_theme, "left_ptr");
    if (!c || !c->image_count) return;
    struct wl_cursor_image *img = c->images[0];
    wl_pointer_set_cursor(g.pointer, g.enter_serial, g.cursor_surface, (int32_t)img->hotspot_x, (int32_t)img->hotspot_y);
    wl_surface_attach(g.cursor_surface, wl_cursor_image_get_buffer(img), 0, 0);
    wl_surface_damage(g.cursor_surface, 0, 0, (int32_t)img->width, (int32_t)img->height);
    wl_surface_commit(g.cursor_surface);
}

static int edge_cursor(uint32_t edge) {
    switch (edge) {
    case 1: return CUR_N; case 2: return CUR_S; case 4: return CUR_W; case 8: return CUR_E;
    case 5: return CUR_NW; case 9: return CUR_NE; case 6: return CUR_SW; case 10: return CUR_SE;
    default: return CUR_DEFAULT;
    }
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
    w->maximized = flags & 1;
    w->fullscreen = (flags & 2) != 0;
    w->activated = (flags & 4) != 0;
    /* Sizes are window geometry: with a titlebar, the client area is BAR shorter.
       Zero means the client chooses: keep the size the guest asked for. */
    int bar = frame_visible(w) ? BAR : 0;
    w->width = width > 0 ? width : w->want_width;
    w->height = height > bar ? height - bar : w->want_height;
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

/* The compositor decides: 1 client side, 2 server side. */
static void on_deco_configure(void *data, struct wl_proxy *deco, uint32_t mode) {
    (void)deco;
    UppWlWindow *w = data;
    if (mode == 1) enable_csd(w);
    else w->csd = 0;
}
static const struct { void (*configure)(void *, struct wl_proxy *, uint32_t); } deco_listener = {on_deco_configure};

/* ---- Pointer ---- */
static void frame_pointer(UppWlWindow *w, int fx, int fy) {
    uint32_t edge;
    int h = hit(w, fx - EDGE, fy - EDGE - BAR, &edge);
    int hover = h == HIT_CLOSE || h == HIT_MAXIMIZE || h == HIT_MINIMIZE ? h : 0;
    if (hover != w->frame.hover) { w->frame.hover = hover; draw_frame(w); }
    int want = h == HIT_EDGE && !w->maximized ? edge_cursor(edge) : CUR_DEFAULT;
    if (want != g.cursor) apply_cursor(want);
}

static void on_ptr_enter(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s, wl_fixed_t x, wl_fixed_t y) {
    (void)d; (void)p;
    g.enter_serial = serial;
    g.px = wl_fixed_to_double(x);
    g.py = wl_fixed_to_double(y);
    g.cursor = -2;
    if ((g.frame_focus = by_frame(s))) {
        g.pointer_focus = NULL;
        frame_pointer(g.frame_focus, (int)g.px, (int)g.py);
        return;
    }
    g.pointer_focus = by_surface(s);
    if (getenv("UPP_TRACE_INPUT")) fprintf(stderr, "[upp-wl] pointer enter surface=%p known=%d at %.0f,%.0f\n", (void *)s, g.pointer_focus != NULL, g.px, g.py);
    apply_cursor(g.cursor_hidden ? -1 : CUR_DEFAULT);
    emit(g.pointer_focus, UPP_WL_MOTION, (int)g.px, (int)g.py, 0, 0, 0);
}
static void on_ptr_leave(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s) {
    (void)d; (void)p; (void)serial; (void)s;
    if (getenv("UPP_TRACE_INPUT")) fprintf(stderr, "[upp-wl] pointer leave surface=%p\n", (void *)s);
    if (g.frame_focus && g.frame_focus->frame.hover) { g.frame_focus->frame.hover = 0; draw_frame(g.frame_focus); }
    emit(g.pointer_focus, UPP_WL_LEAVE, 0, 0, 0, 0, 0);
    g.pointer_focus = g.frame_focus = NULL;
}
static void on_ptr_motion(void *d, struct wl_pointer *p, uint32_t time, wl_fixed_t x, wl_fixed_t y) {
    (void)d; (void)p; (void)time;
    g.px = wl_fixed_to_double(x);
    g.py = wl_fixed_to_double(y);
    if (g.frame_focus) { frame_pointer(g.frame_focus, (int)g.px, (int)g.py); return; }
    emit(g.pointer_focus, UPP_WL_MOTION, (int)g.px, (int)g.py, 0, 0, 0);
}

static void frame_button(UppWlWindow *w, uint32_t serial, uint32_t button, int pressed) {
    uint32_t edge;
    int x = (int)g.px - EDGE, y = (int)g.py - EDGE - BAR;
    int h = hit(w, x, y, &edge);
    if (button == 0x111 && pressed && h == HIT_TITLE) { /* BTN_RIGHT */
        wl_proxy_marshal(w->toplevel, TL_MENU, g.seat, serial, x, y + BAR);
        return;
    }
    if (button != 0x110) return; /* BTN_LEFT */
    if (pressed) {
        w->frame.pressed = h;
        if (h == HIT_EDGE && !w->maximized) wl_proxy_marshal(w->toplevel, TL_RESIZE, g.seat, serial, edge);
        if (h == HIT_TITLE) {
            uint32_t t = now_ms();
            if (t - g.last_title_click < 400) {
                wl_proxy_marshal(w->toplevel, w->maximized ? TL_UNMAXIMIZE : TL_MAXIMIZE);
                g.last_title_click = 0;
            } else {
                g.last_title_click = t;
                wl_proxy_marshal(w->toplevel, TL_MOVE, g.seat, serial);
            }
        }
        return;
    }
    if (h == w->frame.pressed) {
        if (h == HIT_CLOSE) emit(w, UPP_WL_CLOSE, 0, 0, 0, 0, 0);
        else if (h == HIT_MAXIMIZE) wl_proxy_marshal(w->toplevel, w->maximized ? TL_UNMAXIMIZE : TL_MAXIMIZE);
        else if (h == HIT_MINIMIZE) wl_proxy_marshal(w->toplevel, TL_MINIMIZE);
    }
    w->frame.pressed = 0;
}

static void on_ptr_button(void *d, struct wl_pointer *p, uint32_t serial, uint32_t time, uint32_t button, uint32_t state) {
    (void)d; (void)p; (void)time;
    int pressed = state == WL_POINTER_BUTTON_STATE_PRESSED;
    if (g.frame_focus) { frame_button(g.frame_focus, serial, button, pressed); return; }
    emit(g.pointer_focus, UPP_WL_BUTTON, pressed, (int)g.px, (int)g.py, button, 0);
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
    char *map_text = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    if (map_text == MAP_FAILED) return;
    struct xkb_keymap *map = xkb_keymap_new_from_string(g.xkb, map_text, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_COMPILE_NO_FLAGS);
    munmap(map_text, size);
    if (!map) return;
    if (g.xkb_state) xkb_state_unref(g.xkb_state);
    if (g.keymap) xkb_keymap_unref(g.keymap);
    g.keymap = map;
    g.xkb_state = xkb_state_new(map);
}
static void on_kb_enter(void *d, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s, struct wl_array *keys) {
    (void)d; (void)k; (void)serial; (void)keys;
    /* Focus arrives for the window surface, never for its decoration. */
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
/* Capabilities change when devices come and go (mouse unplugged, KVM switch, resume).
   A removed device's objects are released, so the next one is bound afresh. */
static void on_seat_caps(void *d, struct wl_seat *seat, uint32_t caps) {
    (void)d;
    if ((caps & WL_SEAT_CAPABILITY_POINTER) && !g.pointer) {
        g.pointer = wl_seat_get_pointer(seat);
        wl_pointer_add_listener(g.pointer, &pointer_listener, NULL);
        if (g.shape_mgr) g.shape_device = wl_proxy_marshal_constructor(g.shape_mgr, SHAPE_GET_POINTER, &shape_device_iface, NULL, g.pointer);
    } else if (!(caps & WL_SEAT_CAPABILITY_POINTER) && g.pointer) {
        emit(g.pointer_focus, UPP_WL_LEAVE, 0, 0, 0, 0, 0);
        g.pointer_focus = g.frame_focus = NULL;
        if (g.shape_device) { wl_proxy_marshal(g.shape_device, 0); wl_proxy_destroy(g.shape_device); g.shape_device = NULL; }
        if (g.seat_version >= 3) wl_pointer_release(g.pointer); else wl_pointer_destroy(g.pointer);
        g.pointer = NULL;
    }
    if ((caps & WL_SEAT_CAPABILITY_KEYBOARD) && !g.keyboard) {
        g.keyboard = wl_seat_get_keyboard(seat);
        wl_keyboard_add_listener(g.keyboard, &keyboard_listener, NULL);
    } else if (!(caps & WL_SEAT_CAPABILITY_KEYBOARD) && g.keyboard) {
        stop_repeat();
        emit(g.keyboard_focus, UPP_WL_FOCUS, 0, 0, 0, 0, 0);
        g.keyboard_focus = NULL;
        if (g.seat_version >= 3) wl_keyboard_release(g.keyboard); else wl_keyboard_destroy(g.keyboard);
        g.keyboard = NULL;
    }
}
static void on_seat_name(void *d, struct wl_seat *s, const char *n) { (void)d; (void)s; (void)n; }
static const struct wl_seat_listener seat_listener = {.capabilities = on_seat_caps, .name = on_seat_name};

static uint32_t min_u32(uint32_t a, uint32_t b) { return a < b ? a : b; }
static void on_global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t version) {
    (void)d;
    if (!strcmp(iface, "wl_compositor")) g.compositor = wl_registry_bind(r, name, &wl_compositor_interface, min_u32(version, 4));
    else if (!strcmp(iface, "wl_subcompositor")) g.subcompositor = wl_registry_bind(r, name, &wl_subcompositor_interface, 1);
    else if (!strcmp(iface, "wl_shm")) g.shm = wl_registry_bind(r, name, &wl_shm_interface, 1);
    else if (!strcmp(iface, "wl_seat") && !g.seat) {
        g.seat_version = min_u32(version, 5);
        g.seat = wl_registry_bind(r, name, &wl_seat_interface, g.seat_version);
        wl_seat_add_listener(g.seat, &seat_listener, NULL);
    } else if (!strcmp(iface, "xdg_wm_base")) {
        g.wm_base = wl_registry_bind(r, name, &wm_base_iface, min_u32(version, 2));
        wl_proxy_add_listener(g.wm_base, (void (**)(void))&wm_base_listener, NULL);
    } else if (!strcmp(iface, "zxdg_decoration_manager_v1")) {
        g.deco_mgr = wl_registry_bind(r, name, &deco_mgr_iface, 1);
    } else if (!strcmp(iface, "wp_cursor_shape_manager_v1")) {
        g.shape_mgr = wl_registry_bind(r, name, &shape_mgr_iface, 1);
    }
}
static void on_global_remove(void *d, struct wl_registry *r, uint32_t name) { (void)d; (void)r; (void)name; }
static const struct wl_registry_listener registry_listener = {.global = on_global, .global_remove = on_global_remove};

/* Tiling compositors place windows themselves and expect no titlebar. UPP_CSD overrides. */
static int detect_csd_allowed(void) {
    const char *forced = getenv("UPP_CSD");
    if (forced && *forced) return strcmp(forced, "0") != 0;
    static const char *const SOCKETS[] = {"SWAYSOCK", "I3SOCK", "HYPRLAND_INSTANCE_SIGNATURE", "NIRI_SOCKET"};
    for (size_t i = 0; i < sizeof SOCKETS / sizeof *SOCKETS; i++)
        if (getenv(SOCKETS[i])) return 0;
    static const char *const TILING[] = {"sway", "hyprland", "niri", "river", "i3", "dwl", "qtile", "bspwm",
                                         "awesome", "xmonad", "herbstluftwm", "leftwm", "cosmic-tiling"};
    const char *desktop = getenv("XDG_CURRENT_DESKTOP");
    for (size_t i = 0; desktop && i < sizeof TILING / sizeof *TILING; i++)
        if (strcasestr(desktop, TILING[i])) return 0;
    return 1;
}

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
    g.csd_allowed = detect_csd_allowed();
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
    fprintf(stderr, "[upp] Wayland: decorations %s, cursor %s\n",
            g.deco_mgr ? "server side" : g.csd_allowed && g.subcompositor ? "client side" : "none",
            g.shape_mgr ? "cursor-shape" : "theme");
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
    snprintf(w->title, sizeof w->title, "%s", title ? title : "");
    pthread_mutex_lock(&g.lock);
    w->surface = wl_compositor_create_surface(g.compositor);
    w->xdg_surface = wl_proxy_marshal_constructor(g.wm_base, WM_GET_SURFACE, &xdg_surface_iface, NULL, w->surface);
    wl_proxy_add_listener(w->xdg_surface, (void (**)(void))&xdg_surface_listener, w);
    w->toplevel = wl_proxy_marshal_constructor(w->xdg_surface, XS_GET_TOPLEVEL, &xdg_toplevel_iface, NULL);
    wl_proxy_add_listener(w->toplevel, (void (**)(void))&toplevel_listener, w);
    wl_proxy_marshal(w->toplevel, TL_TITLE, w->title);
    wl_proxy_marshal(w->toplevel, TL_APP_ID, "upp");
    if (g.deco_mgr) {
        w->deco = wl_proxy_marshal_constructor(g.deco_mgr, DM_GET, &deco_iface, NULL, w->toplevel);
        wl_proxy_add_listener(w->deco, (void (**)(void))&deco_listener, w);
        wl_proxy_marshal(w->deco, DECO_SET_MODE, 2u); /* ask for server side */
    } else {
        enable_csd(w);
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
    snprintf(w->title, sizeof w->title, "%s", title ? title : "");
    wl_proxy_marshal(w->toplevel, TL_TITLE, w->title);
    draw_frame(w);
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

void upp_wl_show_cursor(int show) {
    pthread_mutex_lock(&g.lock);
    g.cursor_hidden = !show;
    if (g.pointer_focus) apply_cursor(show ? CUR_DEFAULT : -1);
    wl_display_flush(g.display);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_native(UppWlWindow *w, void **display, void **surface) {
    *display = g.display;
    *surface = w->surface;
}

void upp_wl_set_external(UppWlWindow *w, int on) {
    pthread_mutex_lock(&g.lock);
    w->external = on;
    redraw(w);
    pthread_mutex_unlock(&g.lock);
}

void upp_wl_destroy(UppWlWindow *w) {
    pthread_mutex_lock(&g.lock);
    for (UppWlWindow **p = &g.windows; *p; p = &(*p)->next)
        if (*p == w) { *p = w->next; break; }
    if (g.pointer_focus == w) g.pointer_focus = NULL;
    if (g.frame_focus == w) g.frame_focus = NULL;
    if (g.keyboard_focus == w) { g.keyboard_focus = NULL; stop_repeat(); }
    if (w->frame.sub) wl_subsurface_destroy(w->frame.sub);
    if (w->frame.surface) wl_surface_destroy(w->frame.surface);
    free_buffer(&w->frame.buffers[0]);
    free_buffer(&w->frame.buffers[1]);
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
