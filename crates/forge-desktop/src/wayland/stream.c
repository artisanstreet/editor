#include <dlfcn.h>
#include <errno.h>
#include <pipewire/pipewire.h>
#include <pthread.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/builder.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <unistd.h>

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

static void load_pipewire(void) {
    void *library = dlopen("libpipewire-0.3.so.0", RTLD_NOW | RTLD_LOCAL);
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

struct desktop_stream {
    struct pw_main_loop *main;
    struct pw_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook listener;
    struct spa_video_info_raw format;
    struct pw_buffer *pending;
    int error;
};

struct desktop_frame {
    const uint8_t *pixels;
    uint32_t bytes;
    uint32_t stride;
    uint32_t width;
    uint32_t height;
    bool rgb;
};

static void state_changed(void *data, enum pw_stream_state old,
                          enum pw_stream_state state, const char *message) {
    (void)message;
    struct desktop_stream *screen = data;
    if (state == PW_STREAM_STATE_ERROR)
        screen->error = -EIO;
    if (state == PW_STREAM_STATE_UNCONNECTED && old != PW_STREAM_STATE_UNCONNECTED)
        screen->error = -ENOTCONN;
}

static void queue_pending(struct desktop_stream *screen) {
    if (screen->pending) {
        int result = api.pw_stream_queue_buffer(screen->stream, screen->pending);
        if (result < 0)
            screen->error = result;
        screen->pending = NULL;
    }
}

static void format_changed(void *data, uint32_t id, const struct spa_pod *pod) {
    struct desktop_stream *screen = data;
    if (id != SPA_PARAM_Format)
        return;
    queue_pending(screen);
    if (!pod)
        return;
    struct spa_video_info_raw video = {0};
    if (spa_format_video_raw_parse(pod, &video) < 0 ||
        (video.format != SPA_VIDEO_FORMAT_BGRx && video.format != SPA_VIDEO_FORMAT_BGRA &&
         video.format != SPA_VIDEO_FORMAT_RGBx && video.format != SPA_VIDEO_FORMAT_RGBA)) {
        screen->error = -EPROTO;
        return;
    }
    screen->format = video;
    uint8_t space[512];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(space, sizeof(space));
    const struct spa_pod *buffers = spa_pod_builder_add_object(&builder,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(
            (1u << SPA_DATA_MemFd) | (1u << SPA_DATA_MemPtr)));
    int result = api.pw_stream_update_params(screen->stream, &buffers, 1);
    if (result < 0)
        screen->error = result;
}

static void remove_buffer(void *data, struct pw_buffer *buffer) {
    struct desktop_stream *screen = data;
    if (screen->pending == buffer)
        screen->pending = NULL;
}

static void receive_frame(void *data) {
    struct desktop_stream *screen = data;
    struct pw_buffer *incoming;
    while ((incoming = api.pw_stream_dequeue_buffer(screen->stream))) {
        queue_pending(screen);
        screen->pending = incoming;
    }
}

static const struct pw_stream_events events = {
    .version = PW_VERSION_STREAM_EVENTS,
    .state_changed = state_changed,
    .param_changed = format_changed,
    .remove_buffer = remove_buffer,
    .process = receive_frame,
};

void desktop_stream_close(struct desktop_stream *screen) {
    if (screen->stream) {
        queue_pending(screen);
        spa_hook_remove(&screen->listener);
        api.pw_stream_destroy(screen->stream);
    }
    if (screen->core)
        api.pw_core_disconnect(screen->core);
    if (screen->context)
        api.pw_context_destroy(screen->context);
    if (screen->loop)
        pw_loop_leave(screen->loop);
    if (screen->main)
        api.pw_main_loop_destroy(screen->main);
    free(screen);
}

static int connect_screen(struct desktop_stream *screen, uint32_t node) {
    uint8_t space[1024];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(space, sizeof(space));
    const struct spa_pod *format = spa_pod_builder_add_object(&builder,
        SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5,
            SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA,
            SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA),
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(
            &SPA_RECTANGLE(1920, 1080), &SPA_RECTANGLE(1, 1), &SPA_RECTANGLE(8192, 8192)),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(
            &SPA_FRACTION(0, 1), &SPA_FRACTION(0, 1), &SPA_FRACTION(240, 1)));
    api.pw_stream_add_listener(screen->stream, &screen->listener, &events, screen);
    return api.pw_stream_connect(screen->stream, PW_DIRECTION_INPUT, node,
        PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_DONT_RECONNECT,
        &format, 1);
}

int desktop_stream_open(int fd, uint32_t node, struct desktop_stream **output) {
    int status = pthread_once(&initialized, load_pipewire);
    if (status || init_error) {
        close(fd);
        return status ? -status : init_error;
    }
    struct desktop_stream *screen = calloc(1, sizeof(*screen));
    if (!screen) {
        close(fd);
        return -ENOMEM;
    }
    screen->main = api.pw_main_loop_new(NULL);
    if (!screen->main)
        goto failed;
    screen->loop = api.pw_main_loop_get_loop(screen->main);
    pw_loop_enter(screen->loop);
    screen->context = api.pw_context_new(screen->loop, NULL, 0);
    if (!screen->context)
        goto failed;
    screen->core = api.pw_context_connect_fd(screen->context, fd, NULL, 0);
    fd = -1;
    if (!screen->core)
        goto failed;
    screen->stream = api.pw_stream_new(screen->core, "Artisan Remote Desktop", NULL);
    if (!screen->stream)
        goto failed;
    status = connect_screen(screen, node);
    if (status < 0)
        goto failed;
    *output = screen;
    return 0;
failed:
    if (status >= 0)
        status = errno ? -errno : -EIO;
    if (fd >= 0)
        close(fd);
    desktop_stream_close(screen);
    return status;
}

int desktop_stream_read(struct desktop_stream *screen, struct desktop_frame *frame) {
    queue_pending(screen);
    if (screen->error)
        return screen->error;
    int status = pw_loop_iterate(screen->loop, 100);
    if (status < 0 && status != -EINTR)
        return status;
    if (screen->error)
        return screen->error;
    if (!screen->pending)
        return 0;
    struct spa_buffer *buffer = screen->pending->buffer;
    if (!buffer || buffer->n_datas == 0)
        return -EPROTO;
    const struct spa_data *data = &buffer->datas[0];
    const struct spa_chunk *chunk = data->chunk;
    if (!chunk || !chunk->size || (chunk->flags & SPA_CHUNK_FLAG_CORRUPTED))
        return 0;
    if (!data->data || (data->type != SPA_DATA_MemFd && data->type != SPA_DATA_MemPtr))
        return -ENOTSUP;
    if (chunk->stride < 0 || chunk->offset > data->maxsize ||
        chunk->size > data->maxsize - chunk->offset)
        return -EPROTO;
    frame->pixels = (const uint8_t *)data->data + chunk->offset;
    frame->bytes = chunk->size;
    frame->stride = (uint32_t)chunk->stride;
    frame->width = screen->format.size.width;
    frame->height = screen->format.size.height;
    frame->rgb = screen->format.format == SPA_VIDEO_FORMAT_RGBx ||
        screen->format.format == SPA_VIDEO_FORMAT_RGBA;
    return 1;
}
