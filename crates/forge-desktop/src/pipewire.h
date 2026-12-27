#pragma once

#include <dlfcn.h>
#include <errno.h>
#include <pipewire/pipewire.h>
#include <pthread.h>

#define PIPEWIRE_FUNCTIONS(X) \
    X(pw_init) \
    X(pw_main_loop_new) \
    X(pw_main_loop_get_loop) \
    X(pw_main_loop_destroy) \
    X(pw_context_new) \
    X(pw_context_destroy) \
    X(pw_context_connect_fd) \
    X(pw_core_disconnect) \
    X(pw_stream_new) \
    X(pw_stream_destroy) \
    X(pw_stream_add_listener) \
    X(pw_stream_connect) \
    X(pw_stream_update_params) \
    X(pw_stream_dequeue_buffer) \
    X(pw_stream_queue_buffer)

#define DECLARE(function) __typeof__(&function) function;
static struct {
    PIPEWIRE_FUNCTIONS(DECLARE)
} api;

static pthread_once_t initialized = PTHREAD_ONCE_INIT;
static int init_error;

static const char *const library_places[] = {
    "libpipewire-0.3.so.0",
#ifdef PIPEWIRE_PORTAL
    "/run/current-system/sw/lib/libpipewire-0.3.so.0",
#endif
};

static void load_pipewire(void) {
    void *library = NULL;
    for (size_t place = 0; !library && place < SPA_N_ELEMENTS(library_places); place++)
        library = dlopen(library_places[place], RTLD_NOW | RTLD_LOCAL);
    if (!library) {
        init_error = -ENOENT;
        return;
    }
#define RESOLVE(function) \
    api.function = dlsym(library, #function); \
    if (!api.function) { \
        init_error = -ENOSYS; \
        dlclose(library); \
        return; \
    }
    PIPEWIRE_FUNCTIONS(RESOLVE)
    api.pw_init(NULL, NULL);
}

#undef DECLARE
#undef RESOLVE
#undef PIPEWIRE_FUNCTIONS
