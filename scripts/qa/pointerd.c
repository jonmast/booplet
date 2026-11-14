// Minimal persistent wlroots virtual pointer for the headless QA sessions.
//
// Sway's headless backend starts with no input devices, so seat0 advertises no
// pointer capability and `swaymsg seat - cursor set/press/release` is ignored.
// Keeping one virtual pointer alive makes the seat advertise a pointer; the
// actual motion/button events are still injected with swaymsg, which gives us
// absolute logical coordinates for free.
//
// Protocol: wlr-virtual-pointer-unstable-v1 (wlr-protocols, MIT).
// Built on demand by scripts/qa/lib.sh; source is generated from the XML in
// nixpkgs#wlr-protocols, so no generated protocol files live in the repo.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>

#include "wlr-virtual-pointer-unstable-v1-client-protocol.h"

static struct zwlr_virtual_pointer_manager_v1 *manager;
static struct wl_seat *seat;
static struct zwlr_virtual_pointer_v1 *pointer;

static void reg_global(void *data, struct wl_registry *reg, uint32_t name,
                       const char *iface, uint32_t version) {
    (void)data;
    if (strcmp(iface, zwlr_virtual_pointer_manager_v1_interface.name) == 0) {
        manager = wl_registry_bind(reg, name, &zwlr_virtual_pointer_manager_v1_interface,
                                   version < 2 ? version : 2);
    } else if (strcmp(iface, wl_seat_interface.name) == 0 && !seat) {
        seat = wl_registry_bind(reg, name, &wl_seat_interface, version < 5 ? version : 5);
    }
}

static void reg_remove(void *data, struct wl_registry *reg, uint32_t name) {
    (void)data;
    (void)reg;
    (void)name;
}

static const struct wl_registry_listener reg_listener = {reg_global, reg_remove};

int main(void) {
    struct wl_display *dpy = wl_display_connect(NULL);
    if (!dpy) {
        fprintf(stderr, "pointerd: no Wayland display\n");
        return 1;
    }
    struct wl_registry *reg = wl_display_get_registry(dpy);
    wl_registry_add_listener(reg, &reg_listener, NULL);
    wl_display_roundtrip(dpy);
    wl_display_roundtrip(dpy);
    if (!manager) {
        fprintf(stderr, "pointerd: compositor lacks wlr-virtual-pointer\n");
        return 2;
    }
    pointer = zwlr_virtual_pointer_manager_v1_create_virtual_pointer(manager, seat);
    wl_display_flush(dpy);
    fprintf(stderr, "pointerd: ready\n");
    fflush(stderr);
    // Keep the device (and therefore the seat pointer capability) alive.
    while (wl_display_dispatch(dpy) != -1) {
    }
    return 0;
}
