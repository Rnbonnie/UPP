/* X11 backend for guest windows, used when no Wayland compositor is available
   (Xfce, Cinnamon, MATE, i3 and other X11 sessions).
   libX11 is loaded at run time, so neither X11 headers nor libX11 are needed to build.
   The few Xlib structures used are declared from the stable Xlib ABI (x86-64, LP64).
   One lock: XLockDisplay guards both Xlib and the window list, avoiding lock-order cycles. */
#define _GNU_SOURCE
#include "upp_x11.h"

#include <dirent.h>
#include <dlfcn.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <xkbcommon/xkbcommon.h>

typedef unsigned long XID, Atom, KeySym, Time;
typedef void Display, Visual, XImage;
typedef XID Window, Pixmap, Cursor;
typedef void *GC;
typedef struct { unsigned long pixel; unsigned short red, green, blue; char flags, pad; } XColor;
typedef struct { char *res_name, *res_class; } XClassHint;

/* XEvent is a union of 24 longs; fields are read at their ABI offsets. */
typedef union { int type; long pad[24]; } XEvent;
#define EV_I32(e, off) (*(int *)((char *)(e) + (off)))
#define EV_U32(e, off) (*(unsigned *)((char *)(e) + (off)))
#define EV_UL(e, off) (*(unsigned long *)((char *)(e) + (off)))
#define EV_WINDOW(e) EV_UL(e, 32)

enum { KeyPress = 2, KeyRelease = 3, ButtonPress = 4, ButtonRelease = 5, MotionNotify = 6,
       EnterNotify = 7, LeaveNotify = 8, FocusIn = 9, FocusOut = 10, Expose = 12,
       ConfigureNotify = 22, ClientMessage = 33 };
enum { MASK = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x8000 | 0x20000 | 0x200000 };

static struct {
    void *lib;
    int (*InitThreads)(void);
    Display *(*OpenDisplay)(const char *);
    int (*DefaultScreen)(Display *);
    Window (*RootWindow)(Display *, int);
    Visual *(*DefaultVisual)(Display *, int);
    int (*DefaultDepth)(Display *, int);
    GC (*DefaultGC)(Display *, int);
    unsigned long (*BlackPixel)(Display *, int);
    Window (*CreateSimpleWindow)(Display *, Window, int, int, unsigned, unsigned, unsigned, unsigned long, unsigned long);
    int (*SelectInput)(Display *, Window, long);
    int (*MapWindow)(Display *, Window);
    int (*DestroyWindow)(Display *, Window);
    int (*StoreName)(Display *, Window, const char *);
    Atom (*InternAtom)(Display *, const char *, int);
    int (*SetWMProtocols)(Display *, Window, Atom *, int);
    int (*SetClassHint)(Display *, Window, XClassHint *);
    int (*ChangeProperty)(Display *, Window, Atom, Atom, int, int, const unsigned char *, int);
    int (*SendEvent)(Display *, Window, int, long, XEvent *);
    int (*ResizeWindow)(Display *, Window, unsigned, unsigned);
    int (*SetWindowBackgroundPixmap)(Display *, Window, Pixmap);
    int (*Flush)(Display *);
    int (*Pending)(Display *);
    int (*NextEvent)(Display *, XEvent *);
    void (*LockDisplay)(Display *);
    void (*UnlockDisplay)(Display *);
    int (*ConnectionNumber)(Display *);
    int (*LookupString)(void *, char *, int, KeySym *, void *);
    XImage *(*CreateImage)(Display *, Visual *, unsigned, int, int, char *, unsigned, unsigned, int, int);
    int (*PutImage)(Display *, Window, GC, XImage *, int, int, int, int, unsigned, unsigned);
    int (*SetDetectableAutoRepeat)(Display *, int, int *);
    Pixmap (*CreateBitmapFromData)(Display *, Window, const char *, unsigned, unsigned);
    Cursor (*CreatePixmapCursor)(Display *, Pixmap, Pixmap, XColor *, XColor *, unsigned, unsigned);
    int (*DefineCursor)(Display *, Window, Cursor);
    int (*UndefineCursor)(Display *, Window);
} x;

struct UppX11Window {
    uint64_t id;
    Window xid;
    int width, height, external, fullscreen;
    uint32_t *image;
    int image_width, image_height;
    XImage *ximage;
    struct UppX11Window *next;
};

static struct {
    Display *dpy;
    int screen;
    UppWlCallback callback;
    UppX11Window *windows;
    Atom wm_protocols, wm_delete, net_wm_name, utf8, net_wm_state, net_fullscreen;
    Cursor blank;
    int cursor_hidden;
    unsigned char down[256];
} s;

static void *open_libx11(void) {
    const char *names[] = {getenv("UPP_LIBX11"), "libX11.so.6", "libX11.so"};
    for (size_t i = 0; i < 3; i++) {
        void *h = names[i] && *names[i] ? dlopen(names[i], RTLD_NOW | RTLD_LOCAL) : NULL;
        if (h) return h;
    }
    /* NixOS keeps libraries out of the default search path. */
    DIR *store = opendir("/nix/store");
    void *h = NULL;
    for (struct dirent *e; store && !h && (e = readdir(store));) {
        if (!strstr(e->d_name, "-libx11-") || strstr(e->d_name, ".drv") || strstr(e->d_name, "-dev")) continue;
        char path[512];
        snprintf(path, sizeof path, "/nix/store/%s/lib/libX11.so.6", e->d_name);
        h = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    }
    if (store) closedir(store);
    return h;
}

static int load(void) {
    if (!(x.lib = open_libx11())) return -1;
#define SYM(field, name) if (!(*(void **)&x.field = dlsym(x.lib, name))) { fprintf(stderr, "[upp] libX11 lacks %s\n", name); return -2; }
    SYM(InitThreads, "XInitThreads") SYM(OpenDisplay, "XOpenDisplay") SYM(DefaultScreen, "XDefaultScreen")
    SYM(RootWindow, "XRootWindow") SYM(DefaultVisual, "XDefaultVisual") SYM(DefaultDepth, "XDefaultDepth")
    SYM(DefaultGC, "XDefaultGC") SYM(BlackPixel, "XBlackPixel") SYM(CreateSimpleWindow, "XCreateSimpleWindow")
    SYM(SelectInput, "XSelectInput") SYM(MapWindow, "XMapWindow") SYM(DestroyWindow, "XDestroyWindow")
    SYM(StoreName, "XStoreName") SYM(InternAtom, "XInternAtom") SYM(SetWMProtocols, "XSetWMProtocols")
    SYM(SetClassHint, "XSetClassHint") SYM(ChangeProperty, "XChangeProperty") SYM(SendEvent, "XSendEvent")
    SYM(ResizeWindow, "XResizeWindow") SYM(SetWindowBackgroundPixmap, "XSetWindowBackgroundPixmap")
    SYM(Flush, "XFlush") SYM(Pending, "XPending") SYM(NextEvent, "XNextEvent") SYM(LockDisplay, "XLockDisplay")
    SYM(UnlockDisplay, "XUnlockDisplay") SYM(ConnectionNumber, "XConnectionNumber")
    SYM(LookupString, "XLookupString") SYM(CreateImage, "XCreateImage") SYM(PutImage, "XPutImage")
    SYM(SetDetectableAutoRepeat, "XkbSetDetectableAutoRepeat") SYM(CreateBitmapFromData, "XCreateBitmapFromData")
    SYM(CreatePixmapCursor, "XCreatePixmapCursor") SYM(DefineCursor, "XDefineCursor") SYM(UndefineCursor, "XUndefineCursor")
#undef SYM
    return 0;
}

static void emit(UppX11Window *w, uint32_t kind, int a, int b, int c, uint32_t code, uint32_t utf32, unsigned state) {
    if (!w || !s.callback) return;
    uint32_t mods = (state & 1 ? UPP_MOD_SHIFT : 0) | (state & 4 ? UPP_MOD_CTRL : 0) | (state & 8 ? UPP_MOD_ALT : 0) |
                    (state & 2 ? UPP_MOD_CAPS : 0) | (state & 16 ? UPP_MOD_NUM : 0);
    UppWlEvent e = {kind, w->id, a, b, c, code, utf32, mods};
    s.callback(&e);
}

static UppX11Window *by_xid(Window xid) {
    for (UppX11Window *w = s.windows; w; w = w->next)
        if (w->xid == xid) return w;
    return NULL;
}

/* XImage.data sits at offset 16 and f.destroy_image at 96. Detach our pixels before
   destroying so Xlib does not free memory it does not own. */
static void free_ximage(UppX11Window *w) {
    if (!w->ximage) return;
    *(char **)((char *)w->ximage + 16) = NULL;
    int (*destroy)(XImage *) = *(int (**)(XImage *))((char *)w->ximage + 96);
    destroy(w->ximage);
    w->ximage = NULL;
}

static void redraw(UppX11Window *w) {
    if (w->external || !w->ximage) return; /* the background pixel paints the rest */
    x.PutImage(s.dpy, w->xid, x.DefaultGC(s.dpy, s.screen), w->ximage, 0, 0, 0, 0,
               (unsigned)w->image_width, (unsigned)w->image_height);
}

static void key(UppX11Window *w, XEvent *e, int pressed) {
    unsigned keycode = EV_U32(e, 84), state = EV_U32(e, 80);
    if (keycode < 8) return;
    uint32_t utf32 = 0;
    if (pressed) {
        char buf[32];
        KeySym sym = 0;
        x.LookupString(e, buf, sizeof buf, &sym, NULL);
        utf32 = xkb_keysym_to_utf32((xkb_keysym_t)sym);
        /* Ctrl+letter produces a control character, as xkb does on Wayland. */
        if ((state & 4) && ((utf32 >= 'a' && utf32 <= 'z') || (utf32 >= 'A' && utf32 <= 'Z'))) utf32 &= 0x1f;
    }
    int repeat = pressed && s.down[keycode];
    s.down[keycode] = (unsigned char)pressed;
    emit(w, UPP_WL_KEY, pressed, repeat, 0, keycode - 8, utf32, state);
}

static void button(UppX11Window *w, XEvent *e, int pressed) {
    unsigned b = EV_U32(e, 84), state = EV_U32(e, 80);
    int px = EV_I32(e, 64), py = EV_I32(e, 68);
    static const uint32_t CODES[10] = {0, 0x110, 0x112, 0x111, 0, 0, 0, 0, 0x113, 0x114};
    if (b >= 4 && b <= 7) { /* wheel notches, press only */
        if (pressed) emit(w, UPP_WL_WHEEL, b == 4 ? 120 : b == 5 ? -120 : 0, b == 7 ? 120 : b == 6 ? -120 : 0, 0, 0, 0, state);
        return;
    }
    if (b < 10 && CODES[b]) emit(w, UPP_WL_BUTTON, pressed, px, py, CODES[b], 0, state);
}

static void handle(XEvent *e) {
    UppX11Window *w = by_xid(EV_WINDOW(e));
    if (!w) return;
    switch (e->type) {
    case KeyPress: key(w, e, 1); break;
    case KeyRelease: key(w, e, 0); break;
    case ButtonPress: button(w, e, 1); break;
    case ButtonRelease: button(w, e, 0); break;
    case MotionNotify:
    case EnterNotify:
        emit(w, UPP_WL_MOTION, EV_I32(e, 64), EV_I32(e, 68), 0, 0, 0, EV_U32(e, e->type == EnterNotify ? 96 : 80));
        break;
    case LeaveNotify: emit(w, UPP_WL_LEAVE, 0, 0, 0, 0, 0, 0); break;
    case FocusIn:
    case FocusOut:
        if (EV_I32(e, 44) != 5) { /* not NotifyPointer */
            memset(s.down, 0, sizeof s.down);
            emit(w, UPP_WL_FOCUS, e->type == FocusIn, 0, 0, 0, 0, 0);
        }
        break;
    case Expose:
        if (EV_I32(e, 56) == 0) redraw(w);
        break;
    case ConfigureNotify: {
        int width = EV_I32(e, 56), height = EV_I32(e, 60); /* after event, window, x, y */
        if (width != w->width || height != w->height) {
            w->width = width;
            w->height = height;
            emit(w, UPP_WL_CONFIGURE, width, height, w->fullscreen ? 2 : 0, 0, 0, 0);
        }
        break;
    }
    case ClientMessage:
        if (EV_UL(e, 40) == s.wm_protocols && EV_UL(e, 56) == s.wm_delete) emit(w, UPP_WL_CLOSE, 0, 0, 0, 0, 0, 0);
        break;
    }
}

static void *dispatch(void *arg) {
    (void)arg;
    struct pollfd fd = {x.ConnectionNumber(s.dpy), POLLIN, 0};
    XEvent e;
    for (;;) {
        x.LockDisplay(s.dpy);
        while (x.Pending(s.dpy)) {
            x.NextEvent(s.dpy, &e);
            handle(&e);
        }
        x.UnlockDisplay(s.dpy);
        if (poll(&fd, 1, -1) < 0) continue;
        if (fd.revents & (POLLERR | POLLHUP)) break;
    }
    fprintf(stderr, "[upp] X11 connection closed\n");
    return NULL;
}

int upp_x11_connect(UppWlCallback callback) {
    if (load() != 0) return -1;
    x.InitThreads();
    if (!(s.dpy = x.OpenDisplay(NULL))) return -2;
    s.callback = callback;
    s.screen = x.DefaultScreen(s.dpy);
    s.wm_protocols = x.InternAtom(s.dpy, "WM_PROTOCOLS", 0);
    s.wm_delete = x.InternAtom(s.dpy, "WM_DELETE_WINDOW", 0);
    s.net_wm_name = x.InternAtom(s.dpy, "_NET_WM_NAME", 0);
    s.utf8 = x.InternAtom(s.dpy, "UTF8_STRING", 0);
    s.net_wm_state = x.InternAtom(s.dpy, "_NET_WM_STATE", 0);
    s.net_fullscreen = x.InternAtom(s.dpy, "_NET_WM_STATE_FULLSCREEN", 0);
    x.SetDetectableAutoRepeat(s.dpy, 1, NULL);
    Window root = x.RootWindow(s.dpy, s.screen);
    static const char zero[1] = {0};
    Pixmap empty = x.CreateBitmapFromData(s.dpy, root, zero, 1, 1);
    XColor black = {0};
    s.blank = x.CreatePixmapCursor(s.dpy, empty, empty, &black, &black, 0, 0);
    pthread_t thread;
    if (pthread_create(&thread, NULL, dispatch, NULL) != 0) return -3;
    pthread_detach(thread);
    fprintf(stderr, "[upp] X11 display opened\n");
    return 0;
}

UppX11Window *upp_x11_create(uint64_t id, const char *title, int width, int height, uint32_t fill) {
    UppX11Window *w = calloc(1, sizeof *w);
    if (!w) return NULL;
    w->id = id;
    w->width = width > 0 ? width : 800;
    w->height = height > 0 ? height : 600;
    x.LockDisplay(s.dpy);
    w->xid = x.CreateSimpleWindow(s.dpy, x.RootWindow(s.dpy, s.screen), 0, 0, (unsigned)w->width, (unsigned)w->height,
                                  0, x.BlackPixel(s.dpy, s.screen), fill);
    x.SelectInput(s.dpy, w->xid, MASK);
    x.SetWMProtocols(s.dpy, w->xid, &s.wm_delete, 1);
    XClassHint hint = {"upp", "UPP"};
    x.SetClassHint(s.dpy, w->xid, &hint);
    w->next = s.windows;
    s.windows = w;
    x.UnlockDisplay(s.dpy);
    upp_x11_set_title(w, title);
    x.LockDisplay(s.dpy);
    if (s.cursor_hidden) x.DefineCursor(s.dpy, w->xid, s.blank);
    x.MapWindow(s.dpy, w->xid);
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
    return w;
}

void upp_x11_set_title(UppX11Window *w, const char *title) {
    const char *t = title ? title : "";
    x.LockDisplay(s.dpy);
    x.StoreName(s.dpy, w->xid, t);
    x.ChangeProperty(s.dpy, w->xid, s.net_wm_name, s.utf8, 8, 0, (const unsigned char *)t, (int)strlen(t));
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
}

void upp_x11_set_fullscreen(UppX11Window *w, int on) {
    x.LockDisplay(s.dpy);
    w->fullscreen = on;
    XEvent e;
    memset(&e, 0, sizeof e);
    e.type = ClientMessage;
    EV_WINDOW(&e) = w->xid;
    EV_UL(&e, 40) = s.net_wm_state; /* message_type */
    EV_I32(&e, 48) = 32;            /* format */
    EV_UL(&e, 56) = on ? 1 : 0;     /* _NET_WM_STATE_ADD / REMOVE */
    EV_UL(&e, 64) = s.net_fullscreen;
    EV_UL(&e, 80) = 1;              /* source: application */
    x.SendEvent(s.dpy, x.RootWindow(s.dpy, s.screen), 0, 0x80000 | 0x100000, &e);
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
}

void upp_x11_resize(UppX11Window *w, int width, int height) {
    if (width <= 0 || height <= 0) return;
    x.LockDisplay(s.dpy);
    x.ResizeWindow(s.dpy, w->xid, (unsigned)width, (unsigned)height);
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
}

void upp_x11_present(UppX11Window *w, const uint32_t *pixels, int width, int height, int stride) {
    if (width <= 0 || height <= 0 || stride < width * 4) return;
    x.LockDisplay(s.dpy);
    if (w->image_width != width || w->image_height != height || !w->ximage) {
        free_ximage(w);
        free(w->image);
        w->image = malloc((size_t)width * (size_t)height * 4);
        w->image_width = w->image ? width : 0;
        w->image_height = w->image ? height : 0;
        if (w->image)
            w->ximage = x.CreateImage(s.dpy, x.DefaultVisual(s.dpy, s.screen), (unsigned)x.DefaultDepth(s.dpy, s.screen),
                                      2 /* ZPixmap */, 0, (char *)w->image, (unsigned)width, (unsigned)height, 32, 0);
    }
    if (w->image) {
        for (int y = 0; y < height; y++)
            memcpy(w->image + (size_t)y * (size_t)width, (const char *)pixels + (size_t)y * (size_t)stride, (size_t)width * 4);
        redraw(w);
        x.Flush(s.dpy);
    }
    x.UnlockDisplay(s.dpy);
}

void upp_x11_show_cursor(int show) {
    x.LockDisplay(s.dpy);
    s.cursor_hidden = !show;
    for (UppX11Window *w = s.windows; w; w = w->next) {
        if (show) x.UndefineCursor(s.dpy, w->xid);
        else x.DefineCursor(s.dpy, w->xid, s.blank);
    }
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
}

void upp_x11_native(UppX11Window *w, void **display, uint64_t *window) {
    *display = s.dpy;
    *window = w->xid;
}

void upp_x11_set_external(UppX11Window *w, int on) {
    x.LockDisplay(s.dpy);
    w->external = on;
    /* No background repaint under a swapchain; it would flicker on resize. */
    if (on) x.SetWindowBackgroundPixmap(s.dpy, w->xid, 0);
    else redraw(w);
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
}

void upp_x11_destroy(UppX11Window *w) {
    x.LockDisplay(s.dpy);
    for (UppX11Window **p = &s.windows; *p; p = &(*p)->next)
        if (*p == w) { *p = w->next; break; }
    x.DestroyWindow(s.dpy, w->xid);
    free_ximage(w);
    x.Flush(s.dpy);
    x.UnlockDisplay(s.dpy);
    free(w->image);
    free(w);
}
