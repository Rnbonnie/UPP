/* A virtual mouse for tests on wlroots compositors (sway). It keeps one
   zwlr_virtual_pointer_v1 for its whole life, so clients see a stable pointer, and
   reads commands from stdin, one per line:
     move X Y          absolute position on a WIDTHxHEIGHT output
     click [BUTTON]    press and release (evdev code, default BTN_LEFT 0x110)
     down|up [BUTTON]
     wheel STEPS       vertical scroll, positive towards the user
     sleep MS
   Usage: vpointer WIDTH HEIGHT < script */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wayland-client.h>

static const struct wl_interface vp_iface;
static const struct wl_interface *t_create[] = {&wl_seat_interface, &vp_iface};
static const struct wl_message mgr_req[] = {
    {"create_virtual_pointer", "?on", t_create},
    {"destroy", "", NULL},
};
static const struct wl_interface mgr_iface = {"zwlr_virtual_pointer_manager_v1", 1, 2, mgr_req, 0, NULL};
static const struct wl_message vp_req[] = {
    {"motion", "uff", NULL}, {"motion_absolute", "uuuuu", NULL}, {"button", "uuu", NULL},
    {"axis", "uuf", NULL}, {"frame", "", NULL}, {"axis_source", "u", NULL},
    {"axis_stop", "uu", NULL}, {"axis_discrete", "uufi", NULL}, {"destroy", "", NULL},
};
static const struct wl_interface vp_iface = {"zwlr_virtual_pointer_v1", 1, 9, vp_req, 0, NULL};
enum { MOTION_ABS = 1, BUTTON = 2, AXIS = 3, FRAME = 4, AXIS_SOURCE = 5, AXIS_DISCRETE = 7 };

static struct wl_seat *seat;
static struct wl_proxy *mgr;

static void global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t v) {
    (void)d; (void)v;
    if (!strcmp(iface, "wl_seat") && !seat) seat = wl_registry_bind(r, name, &wl_seat_interface, 1);
    if (!strcmp(iface, "zwlr_virtual_pointer_manager_v1")) mgr = wl_registry_bind(r, name, &mgr_iface, 1);
}
static void global_remove(void *d, struct wl_registry *r, uint32_t n) { (void)d; (void)r; (void)n; }
static const struct wl_registry_listener reg = {global, global_remove};

static uint32_t ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint32_t)(t.tv_sec * 1000 + t.tv_nsec / 1000000);
}

int main(int argc, char **argv) {
    if (argc < 3) { fprintf(stderr, "usage: vpointer WIDTH HEIGHT < script\n"); return 2; }
    uint32_t w = atoi(argv[1]), h = atoi(argv[2]);
    struct wl_display *dpy = wl_display_connect(NULL);
    if (!dpy) { fprintf(stderr, "vpointer: no Wayland display\n"); return 1; }
    wl_registry_add_listener(wl_display_get_registry(dpy), &reg, NULL);
    wl_display_roundtrip(dpy);
    if (!mgr) { fprintf(stderr, "vpointer: compositor lacks zwlr_virtual_pointer_manager_v1\n"); return 1; }
    struct wl_proxy *vp = wl_proxy_marshal_constructor(mgr, 0, &vp_iface, seat, NULL);
    wl_display_roundtrip(dpy);
    char line[256];
    while (fgets(line, sizeof line, stdin)) {
        char cmd[32] = "";
        long a = 0, b = 0;
        int n = sscanf(line, "%31s %li %li", cmd, &a, &b);
        if (n < 1) continue;
        if (!strcmp(cmd, "move")) {
            wl_proxy_marshal(vp, MOTION_ABS, ms(), (uint32_t)a, (uint32_t)b, w, h);
            wl_proxy_marshal(vp, FRAME);
        } else if (!strcmp(cmd, "click") || !strcmp(cmd, "down") || !strcmp(cmd, "up")) {
            uint32_t button = n >= 2 ? (uint32_t)a : 0x110;
            if (strcmp(cmd, "up")) { wl_proxy_marshal(vp, BUTTON, ms(), button, 1); wl_proxy_marshal(vp, FRAME); }
            if (!strcmp(cmd, "click")) { wl_display_flush(dpy); struct timespec t = {0, 80000000}; nanosleep(&t, NULL); }
            if (strcmp(cmd, "down")) { wl_proxy_marshal(vp, BUTTON, ms(), button, 0); wl_proxy_marshal(vp, FRAME); }
        } else if (!strcmp(cmd, "wheel")) {
            wl_proxy_marshal(vp, AXIS_SOURCE, 0); /* wheel */
            wl_proxy_marshal(vp, AXIS_DISCRETE, ms(), 0, wl_fixed_from_int(10 * (int)a), (int32_t)a);
            wl_proxy_marshal(vp, FRAME);
        } else if (!strcmp(cmd, "sleep")) {
            wl_display_flush(dpy);
            struct timespec t = {a / 1000, (a % 1000) * 1000000};
            nanosleep(&t, NULL);
        }
        wl_display_roundtrip(dpy);
        fprintf(stderr, "vpointer: %s", line);
    }
    wl_proxy_marshal(vp, 8);
    wl_display_roundtrip(dpy);
    wl_display_disconnect(dpy);
    return 0;
}
