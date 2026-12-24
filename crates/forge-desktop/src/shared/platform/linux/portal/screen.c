#include <dlfcn.h>
#include <errno.h>
#include <linux/dma-buf.h>
#include <pipewire/pipewire.h>
#include <pthread.h>
#include <spa/buffer/meta.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/builder.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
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
    X(pw_stream_set_active) \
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
    "/run/current-system/sw/lib/libpipewire-0.3.so.0",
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

#define CURSOR_SIDE 384
#define CURSOR_META(side) \
    ((int)(sizeof(struct spa_meta_cursor) + sizeof(struct spa_meta_bitmap) + (side) * (side) * 4))
#define DAMAGE_META(regions) ((int)(sizeof(struct spa_meta_region) * (regions)))

enum { FRAME_ARRIVED = 1, CURSOR_CHANGED = 2 };

struct desktop_cursor {
    const uint8_t *pixels;
    int32_t x;
    int32_t y;
    int32_t hot_x;
    int32_t hot_y;
    uint32_t width;
    uint32_t height;
    uint32_t serial;
    bool visible;
    bool rgb;
};

struct desktop_picture {
    const uint8_t *pixels;
    uint64_t bytes;
    uint32_t stride;
    uint32_t width;
    uint32_t height;
    uint32_t transform;
    bool rgb;
};

struct desktop_screen {
    struct pw_main_loop *main;
    struct pw_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_source *waker;
    struct spa_hook listener;
    struct spa_video_info_raw format;
    struct pw_buffer *pending;
    struct desktop_cursor cursor;
    uint8_t *bitmap;
    void *mapped;
    size_t mapped_bytes;
    int mapped_fd;
    int error;
    int arrived;
};

static void state_changed(void *data, enum pw_stream_state old,
                          enum pw_stream_state state, const char *message) {
    (void)message;
    struct desktop_screen *screen = data;
    if (state == PW_STREAM_STATE_ERROR)
        screen->error = -EIO;
    if (state == PW_STREAM_STATE_UNCONNECTED && old != PW_STREAM_STATE_UNCONNECTED)
        screen->error = -ENOTCONN;
}

static void unmap(struct desktop_screen *screen) {
    if (!screen->mapped)
        return;
    struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ};
    ioctl(screen->mapped_fd, DMA_BUF_IOCTL_SYNC, &sync);
    munmap(screen->mapped, screen->mapped_bytes);
    screen->mapped = NULL;
}

static void give_back(struct desktop_screen *screen, struct pw_buffer *buffer) {
    int result = api.pw_stream_queue_buffer(screen->stream, buffer);
    if (result < 0)
        screen->error = result;
}

static void give_back_pending(struct desktop_screen *screen) {
    unmap(screen);
    if (screen->pending)
        give_back(screen, screen->pending);
    screen->pending = NULL;
}

static bool readable(enum spa_video_format format) {
    return format == SPA_VIDEO_FORMAT_BGRx || format == SPA_VIDEO_FORMAT_BGRA ||
        format == SPA_VIDEO_FORMAT_RGBx || format == SPA_VIDEO_FORMAT_RGBA;
}

static const struct spa_pod *ask_for_meta(struct spa_pod_builder *builder,
                                          enum spa_meta_type type, int usual, int least,
                                          int most) {
    return spa_pod_builder_add_object(builder,
        SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(type),
        SPA_PARAM_META_size, SPA_POD_CHOICE_RANGE_Int(usual, least, most));
}

static void format_changed(void *data, uint32_t id, const struct spa_pod *pod) {
    struct desktop_screen *screen = data;
    if (id != SPA_PARAM_Format)
        return;
    give_back_pending(screen);
    if (!pod)
        return;
    struct spa_video_info_raw video = {0};
    if (spa_format_video_raw_parse(pod, &video) < 0 || !readable(video.format)) {
        screen->error = -EPROTO;
        return;
    }
    screen->format = video;
    bool device = spa_pod_find_prop(pod, NULL, SPA_FORMAT_VIDEO_modifier) != NULL;
    int kinds = device ? 1 << SPA_DATA_DmaBuf : (1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr);
    uint8_t space[2048];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(space, sizeof(space));
    int turn = (int)sizeof(struct spa_meta_videotransform);
    const struct spa_pod *params[] = {
        spa_pod_builder_add_object(&builder,
            SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
            SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(kinds)),
        ask_for_meta(&builder, SPA_META_Cursor, CURSOR_META(64), CURSOR_META(1),
                     CURSOR_META(CURSOR_SIDE)),
        ask_for_meta(&builder, SPA_META_VideoDamage, DAMAGE_META(16), DAMAGE_META(1),
                     DAMAGE_META(16)),
        ask_for_meta(&builder, SPA_META_VideoTransform, turn, turn, turn),
    };
    int result = api.pw_stream_update_params(screen->stream, params, SPA_N_ELEMENTS(params));
    if (result < 0)
        screen->error = result;
}

static void remove_buffer(void *data, struct pw_buffer *buffer) {
    struct desktop_screen *screen = data;
    if (screen->pending == buffer) {
        unmap(screen);
        screen->pending = NULL;
    }
}

static void take_bitmap(struct desktop_screen *screen, const struct spa_meta *meta,
                        const struct spa_meta_cursor *cursor) {
    if (meta->size < sizeof(*cursor) + sizeof(struct spa_meta_bitmap) ||
        cursor->bitmap_offset < sizeof(*cursor) ||
        cursor->bitmap_offset > meta->size - sizeof(struct spa_meta_bitmap))
        return;
    const struct spa_meta_bitmap *bitmap =
        SPA_PTROFF(cursor, cursor->bitmap_offset, const struct spa_meta_bitmap);
    uint32_t width = bitmap->size.width, height = bitmap->size.height;
    struct desktop_cursor *seen = &screen->cursor;
    seen->serial++;
    seen->width = 0;
    seen->height = 0;
    if (!width || !height || width > CURSOR_SIDE || height > CURSOR_SIDE ||
        !readable(bitmap->format) || bitmap->stride < (int32_t)(width * 4))
        return;
    uint64_t end = (uint64_t)cursor->bitmap_offset + bitmap->offset +
        (uint64_t)bitmap->stride * (height - 1) + width * 4;
    if (end > meta->size)
        return;
    uint8_t *copy = realloc(screen->bitmap, (size_t)width * height * 4);
    if (!copy)
        return;
    screen->bitmap = copy;
    for (uint32_t row = 0; row < height; row++)
        memcpy(copy + (size_t)row * width * 4,
               SPA_PTROFF(bitmap, bitmap->offset + (size_t)row * bitmap->stride, uint8_t),
               width * 4);
    seen->pixels = copy;
    seen->width = width;
    seen->height = height;
    seen->hot_x = cursor->hotspot.x;
    seen->hot_y = cursor->hotspot.y;
    seen->rgb = bitmap->format == SPA_VIDEO_FORMAT_RGBx ||
        bitmap->format == SPA_VIDEO_FORMAT_RGBA;
}

static void take_cursor(struct desktop_screen *screen, struct spa_buffer *buffer) {
    const struct spa_meta *meta = spa_buffer_find_meta(buffer, SPA_META_Cursor);
    if (!meta || meta->size < sizeof(struct spa_meta_cursor))
        return;
    const struct spa_meta_cursor *cursor = meta->data;
    screen->cursor.visible = spa_meta_cursor_is_valid(cursor);
    screen->arrived |= CURSOR_CHANGED;
    if (!screen->cursor.visible)
        return;
    screen->cursor.x = cursor->position.x;
    screen->cursor.y = cursor->position.y;
    if (cursor->bitmap_offset)
        take_bitmap(screen, meta, cursor);
}

static bool painted(struct spa_buffer *buffer) {
    if (!buffer->n_datas || !buffer->datas[0].chunk)
        return false;
    const struct spa_data *data = &buffer->datas[0];
    if (data->chunk->flags & SPA_CHUNK_FLAG_CORRUPTED)
        return false;
    return data->type == SPA_DATA_DmaBuf || data->chunk->size;
}

static void receive(void *data) {
    struct desktop_screen *screen = data;
    struct pw_buffer *incoming;
    while ((incoming = api.pw_stream_dequeue_buffer(screen->stream))) {
        if (incoming->buffer)
            take_cursor(screen, incoming->buffer);
        if (!incoming->buffer || !painted(incoming->buffer)) {
            give_back(screen, incoming);
            continue;
        }
        give_back_pending(screen);
        screen->pending = incoming;
        screen->arrived |= FRAME_ARRIVED;
    }
}

static const struct pw_stream_events events = {
    .version = PW_VERSION_STREAM_EVENTS,
    .state_changed = state_changed,
    .param_changed = format_changed,
    .remove_buffer = remove_buffer,
    .process = receive,
};

static void woken(void *data, uint64_t count) {
    (void)data;
    (void)count;
}

void desktop_screen_close(struct desktop_screen *screen) {
    if (screen->stream) {
        give_back_pending(screen);
        spa_hook_remove(&screen->listener);
        api.pw_stream_destroy(screen->stream);
    }
    if (screen->core)
        api.pw_core_disconnect(screen->core);
    if (screen->context)
        api.pw_context_destroy(screen->context);
    if (screen->waker)
        pw_loop_destroy_source(screen->loop, screen->waker);
    if (screen->loop)
        pw_loop_leave(screen->loop);
    if (screen->main)
        api.pw_main_loop_destroy(screen->main);
    free(screen->bitmap);
    free(screen);
}

static const struct spa_pod *offer(struct spa_pod_builder *builder, bool device) {
    struct spa_pod_frame frame;
    spa_pod_builder_push_object(builder, &frame, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(builder,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5,
            SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA,
            SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA),
        0);
    if (device) {
        spa_pod_builder_prop(builder, SPA_FORMAT_VIDEO_modifier, SPA_POD_PROP_FLAG_MANDATORY);
        spa_pod_builder_long(builder, 0);
    }
    spa_pod_builder_add(builder,
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(
            &SPA_RECTANGLE(1920, 1080), &SPA_RECTANGLE(1, 1), &SPA_RECTANGLE(8192, 8192)),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(
            &SPA_FRACTION(0, 1), &SPA_FRACTION(0, 1), &SPA_FRACTION(240, 1)),
        0);
    return spa_pod_builder_pop(builder, &frame);
}

int desktop_screen_open(int fd, uint32_t node, struct desktop_screen **output) {
    int status = pthread_once(&initialized, load_pipewire);
    if (status || init_error) {
        close(fd);
        return status ? -status : init_error;
    }
    struct desktop_screen *screen = calloc(1, sizeof(*screen));
    if (!screen) {
        close(fd);
        return -ENOMEM;
    }
    uint8_t space[2048];
    struct spa_pod_builder builder = SPA_POD_BUILDER_INIT(space, sizeof(space));
    const struct spa_pod *formats[2];
    screen->main = api.pw_main_loop_new(NULL);
    if (!screen->main)
        goto failed;
    screen->loop = api.pw_main_loop_get_loop(screen->main);
    pw_loop_enter(screen->loop);
    screen->waker = pw_loop_add_event(screen->loop, woken, screen);
    if (!screen->waker)
        goto failed;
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
    api.pw_stream_add_listener(screen->stream, &screen->listener, &events, screen);
    formats[0] = offer(&builder, false);
    formats[1] = offer(&builder, true);
    status = api.pw_stream_connect(screen->stream, PW_DIRECTION_INPUT, node,
        PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_DONT_RECONNECT |
            PW_STREAM_FLAG_NO_CONVERT,
        formats, 2);
    if (status < 0)
        goto failed;
    *output = screen;
    return 0;
failed:
    if (status >= 0)
        status = errno ? -errno : -EIO;
    if (fd >= 0)
        close(fd);
    desktop_screen_close(screen);
    return status;
}

int desktop_screen_step(struct desktop_screen *screen, int milliseconds) {
    if (screen->error)
        return screen->error;
    int status = pw_loop_iterate(screen->loop, milliseconds);
    if (status < 0 && status != -EINTR)
        return status;
    if (screen->error)
        return screen->error;
    int arrived = screen->arrived;
    screen->arrived = 0;
    return arrived;
}

void desktop_screen_wake(struct desktop_screen *screen) {
    pw_loop_signal_event(screen->loop, screen->waker);
}

int desktop_screen_run(struct desktop_screen *screen, bool active) {
    return api.pw_stream_set_active(screen->stream, active);
}

void desktop_screen_cursor(const struct desktop_screen *screen, struct desktop_cursor *cursor) {
    *cursor = screen->cursor;
}

static int map_device(struct desktop_screen *screen, const struct spa_data *data, size_t bytes) {
    void *mapped = mmap(NULL, bytes, PROT_READ, MAP_SHARED, (int)data->fd, data->mapoffset);
    if (mapped == MAP_FAILED)
        return -errno;
    screen->mapped = mapped;
    screen->mapped_bytes = bytes;
    screen->mapped_fd = (int)data->fd;
    struct dma_buf_sync sync = {.flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ};
    return ioctl(screen->mapped_fd, DMA_BUF_IOCTL_SYNC, &sync) < 0 ? -errno : 0;
}

int desktop_screen_picture(struct desktop_screen *screen, struct desktop_picture *picture) {
    if (!screen->pending)
        return 0;
    struct spa_buffer *buffer = screen->pending->buffer;
    const struct spa_data *data = &buffer->datas[0];
    const struct spa_chunk *chunk = data->chunk;
    if (chunk->stride <= 0)
        return -EPROTO;
    picture->stride = (uint32_t)chunk->stride;
    picture->width = screen->format.size.width;
    picture->height = screen->format.size.height;
    picture->rgb = screen->format.format == SPA_VIDEO_FORMAT_RGBx ||
        screen->format.format == SPA_VIDEO_FORMAT_RGBA;
    const struct spa_meta_videotransform *turn = spa_buffer_find_meta_data(
        buffer, SPA_META_VideoTransform, sizeof(*turn));
    picture->transform = turn ? turn->transform : 0;
    if (data->type == SPA_DATA_DmaBuf) {
        size_t bytes = (size_t)chunk->offset + (size_t)picture->stride * picture->height;
        unmap(screen);
        int status = map_device(screen, data, bytes);
        if (status < 0)
            return status;
        picture->pixels = (const uint8_t *)screen->mapped + chunk->offset;
        picture->bytes = bytes - chunk->offset;
        return 1;
    }
    if (!data->data || chunk->offset > data->maxsize ||
        chunk->size > data->maxsize - chunk->offset)
        return -EPROTO;
    picture->pixels = (const uint8_t *)data->data + chunk->offset;
    picture->bytes = chunk->size;
    return 1;
}

bool desktop_screen_damaged(const struct desktop_screen *screen) {
    if (!screen->pending)
        return false;
    const struct spa_meta *meta =
        spa_buffer_find_meta(screen->pending->buffer, SPA_META_VideoDamage);
    if (!meta || meta->size < sizeof(struct spa_meta_region))
        return true;
    return spa_meta_region_is_valid((const struct spa_meta_region *)meta->data);
}

void desktop_screen_release(struct desktop_screen *screen) {
    give_back_pending(screen);
}
