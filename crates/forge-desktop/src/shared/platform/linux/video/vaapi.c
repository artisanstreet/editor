#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <va/va.h>
#include <va/va_enc_h264.h>

enum {
    STEP_LIBRARY = 1,
    STEP_DEVICE,
    STEP_PROFILE,
    STEP_CONFIG,
    STEP_SURFACES,
    STEP_CONTEXT,
    STEP_UPLOAD,
    STEP_PARAMETERS,
    STEP_ENCODE,
    STEP_RESULT,
};

enum { INPUTS = 1, PICTURES = 2, SURFACES = INPUTS + PICTURES };

struct failure {
    int32_t step;
    int32_t status;
};

struct shape {
    uint32_t width;
    uint32_t height;
    uint32_t rate;
    uint32_t level;
};

struct header {
    const uint8_t *bytes;
    uint32_t length;
    uint32_t bits;
};

struct order {
    int32_t key;
    uint16_t frame;
    uint16_t previous;
    uint16_t order;
    uint16_t previous_order;
    uint16_t number;
    struct header sequence;
    struct header picture;
    struct header slice;
};

struct planes {
    const uint8_t *luma;
    const uint8_t *blue;
    const uint8_t *red;
};

struct library {
    void *drm;
    void *va;
    VADisplay (*GetDisplayDRM)(int);
    __typeof__(&vaInitialize) Initialize;
    __typeof__(&vaTerminate) Terminate;
    __typeof__(&vaSetInfoCallback) SetInfoCallback;
    __typeof__(&vaMaxNumProfiles) MaxNumProfiles;
    __typeof__(&vaQueryConfigProfiles) QueryConfigProfiles;
    __typeof__(&vaMaxNumEntrypoints) MaxNumEntrypoints;
    __typeof__(&vaQueryConfigEntrypoints) QueryConfigEntrypoints;
    __typeof__(&vaGetConfigAttributes) GetConfigAttributes;
    __typeof__(&vaCreateConfig) CreateConfig;
    __typeof__(&vaDestroyConfig) DestroyConfig;
    __typeof__(&vaCreateSurfaces) CreateSurfaces;
    __typeof__(&vaDestroySurfaces) DestroySurfaces;
    __typeof__(&vaCreateContext) CreateContext;
    __typeof__(&vaDestroyContext) DestroyContext;
    __typeof__(&vaCreateBuffer) CreateBuffer;
    __typeof__(&vaDestroyBuffer) DestroyBuffer;
    __typeof__(&vaMapBuffer) MapBuffer;
    __typeof__(&vaUnmapBuffer) UnmapBuffer;
    __typeof__(&vaBeginPicture) BeginPicture;
    __typeof__(&vaRenderPicture) RenderPicture;
    __typeof__(&vaEndPicture) EndPicture;
    __typeof__(&vaSyncSurface) SyncSurface;
    __typeof__(&vaCreateImage) CreateImage;
    __typeof__(&vaDeriveImage) DeriveImage;
    __typeof__(&vaPutImage) PutImage;
    __typeof__(&vaDestroyImage) DestroyImage;
};

struct artisan_encoder {
    struct library library;
    int device;
    VADisplay display;
    VAConfigID config;
    VAContextID context;
    VASurfaceID surfaces[SURFACES];
    VABufferID coded;
    VAProfile profile;
    uint32_t packed;
    uint32_t control;
    struct shape shape;
    uint32_t current;
};

static void quiet(void *context, const char *message) {
    (void)context;
    (void)message;
}

static int load(struct library *library) {
    library->va = dlopen("libva.so.2", RTLD_NOW | RTLD_LOCAL);
    library->drm = dlopen("libva-drm.so.2", RTLD_NOW | RTLD_LOCAL);
    if (library->va == NULL || library->drm == NULL) {
        return 0;
    }
    int complete = 1;
#define LOAD(from, name)                                         \
    do {                                                         \
        *(void **)&library->name = dlsym(library->from, "va" #name); \
        complete = complete && library->name != NULL;            \
    } while (0)
    LOAD(drm, GetDisplayDRM);
    LOAD(va, Initialize);
    LOAD(va, Terminate);
    LOAD(va, SetInfoCallback);
    LOAD(va, MaxNumProfiles);
    LOAD(va, QueryConfigProfiles);
    LOAD(va, MaxNumEntrypoints);
    LOAD(va, QueryConfigEntrypoints);
    LOAD(va, GetConfigAttributes);
    LOAD(va, CreateConfig);
    LOAD(va, DestroyConfig);
    LOAD(va, CreateSurfaces);
    LOAD(va, DestroySurfaces);
    LOAD(va, CreateContext);
    LOAD(va, DestroyContext);
    LOAD(va, CreateBuffer);
    LOAD(va, DestroyBuffer);
    LOAD(va, MapBuffer);
    LOAD(va, UnmapBuffer);
    LOAD(va, BeginPicture);
    LOAD(va, RenderPicture);
    LOAD(va, EndPicture);
    LOAD(va, SyncSurface);
    LOAD(va, CreateImage);
    LOAD(va, DeriveImage);
    LOAD(va, PutImage);
    LOAD(va, DestroyImage);
#undef LOAD
    return complete;
}

static void unload(struct library *library) {
    if (library->drm != NULL) {
        dlclose(library->drm);
    }
    if (library->va != NULL) {
        dlclose(library->va);
    }
    memset(library, 0, sizeof *library);
}

static struct failure fail(int32_t step, VAStatus status) {
    return (struct failure){.step = step, .status = status};
}

static int entry_point(struct artisan_encoder *encoder, VAProfile profile, VAEntrypoint *chosen) {
    struct library *va = &encoder->library;
    int count = va->MaxNumEntrypoints(encoder->display);
    VAEntrypoint *points = calloc((size_t)(count > 0 ? count : 1), sizeof *points);
    if (points == NULL) {
        return 0;
    }
    int found = 0;
    if (va->QueryConfigEntrypoints(encoder->display, profile, points, &count) == VA_STATUS_SUCCESS) {
        for (int index = 0; index < count; index++) {
            if (points[index] == VAEntrypointEncSlice ||
                (points[index] == VAEntrypointEncSliceLP && !found)) {
                *chosen = points[index];
                found = 1;
            }
        }
    }
    free(points);
    return found;
}

static struct failure configure(struct artisan_encoder *encoder) {
    static const VAProfile wanted[] = {
        VAProfileH264High,
        VAProfileH264Main,
        VAProfileH264ConstrainedBaseline,
    };
    struct library *va = &encoder->library;
    struct failure last = fail(STEP_PROFILE, VA_STATUS_ERROR_UNSUPPORTED_PROFILE);
    for (size_t index = 0; index < sizeof wanted / sizeof wanted[0]; index++) {
        VAEntrypoint point;
        if (!entry_point(encoder, wanted[index], &point)) {
            continue;
        }
        VAConfigAttrib attributes[] = {
            {.type = VAConfigAttribRTFormat},
            {.type = VAConfigAttribRateControl},
            {.type = VAConfigAttribEncPackedHeaders},
            {.type = VAConfigAttribMaxPictureWidth},
            {.type = VAConfigAttribMaxPictureHeight},
        };
        VAStatus status = va->GetConfigAttributes(
            encoder->display, wanted[index], point, attributes, 5);
        if (status != VA_STATUS_SUCCESS) {
            last = fail(STEP_CONFIG, status);
            continue;
        }
        uint32_t format = attributes[0].value;
        uint32_t control = attributes[1].value;
        uint32_t packed = attributes[2].value;
        if (format == VA_ATTRIB_NOT_SUPPORTED || !(format & VA_RT_FORMAT_YUV420)) {
            continue;
        }
        if ((attributes[3].value != VA_ATTRIB_NOT_SUPPORTED &&
             attributes[3].value < encoder->shape.width) ||
            (attributes[4].value != VA_ATTRIB_NOT_SUPPORTED &&
             attributes[4].value < encoder->shape.height)) {
            last = fail(STEP_PROFILE, VA_STATUS_ERROR_RESOLUTION_NOT_SUPPORTED);
            continue;
        }
        if (control == VA_ATTRIB_NOT_SUPPORTED) {
            encoder->control = VA_RC_NONE;
        } else if (control & VA_RC_VBR) {
            encoder->control = VA_RC_VBR;
        } else if (control & VA_RC_CBR) {
            encoder->control = VA_RC_CBR;
        } else {
            encoder->control = VA_RC_CQP;
        }
        encoder->packed = packed == VA_ATTRIB_NOT_SUPPORTED
                              ? 0
                              : packed & (VA_ENC_PACKED_HEADER_SEQUENCE |
                                          VA_ENC_PACKED_HEADER_PICTURE |
                                          VA_ENC_PACKED_HEADER_SLICE);
        VAConfigAttrib chosen[3] = {
            {.type = VAConfigAttribRTFormat, .value = VA_RT_FORMAT_YUV420},
        };
        int count = 1;
        if (encoder->control != VA_RC_NONE) {
            chosen[count++] = (VAConfigAttrib){
                .type = VAConfigAttribRateControl, .value = encoder->control};
        }
        if (encoder->packed != 0) {
            chosen[count++] = (VAConfigAttrib){
                .type = VAConfigAttribEncPackedHeaders, .value = encoder->packed};
        }
        status = va->CreateConfig(
            encoder->display, wanted[index], point, chosen, count, &encoder->config);
        if (status == VA_STATUS_SUCCESS) {
            encoder->profile = wanted[index];
            return fail(0, VA_STATUS_SUCCESS);
        }
        last = fail(STEP_CONFIG, status);
    }
    return last;
}

static struct failure allocate(struct artisan_encoder *encoder) {
    struct library *va = &encoder->library;
    uint32_t width = (encoder->shape.width + 15) & ~15U;
    uint32_t height = (encoder->shape.height + 15) & ~15U;
    VAStatus status = va->CreateSurfaces(encoder->display, VA_RT_FORMAT_YUV420, width, height,
                                         encoder->surfaces, SURFACES, NULL, 0);
    if (status != VA_STATUS_SUCCESS) {
        for (int index = 0; index < SURFACES; index++) {
            encoder->surfaces[index] = VA_INVALID_SURFACE;
        }
        return fail(STEP_SURFACES, status);
    }
    status = va->CreateContext(encoder->display, encoder->config, (int)width, (int)height,
                               VA_PROGRESSIVE, encoder->surfaces, SURFACES, &encoder->context);
    if (status != VA_STATUS_SUCCESS) {
        encoder->context = VA_INVALID_ID;
        return fail(STEP_CONTEXT, status);
    }
    status = va->CreateBuffer(encoder->display, encoder->context, VAEncCodedBufferType,
                              width * height * 2 + 65536, 1, NULL, &encoder->coded);
    if (status != VA_STATUS_SUCCESS) {
        encoder->coded = VA_INVALID_ID;
        return fail(STEP_CONTEXT, status);
    }
    return fail(0, VA_STATUS_SUCCESS);
}

static void reset(struct artisan_encoder *encoder) {
    struct library *va = &encoder->library;
    if (encoder->coded != VA_INVALID_ID) {
        va->DestroyBuffer(encoder->display, encoder->coded);
    }
    if (encoder->context != VA_INVALID_ID) {
        va->DestroyContext(encoder->display, encoder->context);
    }
    if (encoder->surfaces[0] != VA_INVALID_SURFACE) {
        va->DestroySurfaces(encoder->display, encoder->surfaces, SURFACES);
    }
    if (encoder->config != VA_INVALID_ID) {
        va->DestroyConfig(encoder->display, encoder->config);
    }
    if (encoder->display != NULL) {
        va->Terminate(encoder->display);
    }
    if (encoder->device >= 0) {
        close(encoder->device);
    }
    encoder->coded = VA_INVALID_ID;
    encoder->context = VA_INVALID_ID;
    encoder->config = VA_INVALID_ID;
    encoder->display = NULL;
    encoder->device = -1;
    for (int index = 0; index < SURFACES; index++) {
        encoder->surfaces[index] = VA_INVALID_SURFACE;
    }
}

void artisan_encoder_close(struct artisan_encoder *encoder) {
    reset(encoder);
    unload(&encoder->library);
    free(encoder);
}

static struct failure try_device(struct artisan_encoder *encoder, const char *path) {
    struct library *va = &encoder->library;
    encoder->device = open(path, O_RDWR | O_CLOEXEC);
    if (encoder->device < 0) {
        return fail(STEP_DEVICE, 0);
    }
    encoder->display = va->GetDisplayDRM(encoder->device);
    if (encoder->display == NULL) {
        return fail(STEP_DEVICE, 0);
    }
    va->SetInfoCallback(encoder->display, quiet, NULL);
    int major;
    int minor;
    VAStatus status = va->Initialize(encoder->display, &major, &minor);
    if (status != VA_STATUS_SUCCESS) {
        return fail(STEP_DEVICE, status);
    }
    struct failure failure = configure(encoder);
    return failure.step != 0 ? failure : allocate(encoder);
}

struct failure artisan_encoder_open(const struct shape *shape, struct artisan_encoder **opened,
                                    int32_t *profile) {
    struct artisan_encoder *encoder = calloc(1, sizeof *encoder);
    if (encoder == NULL) {
        return fail(STEP_CONTEXT, VA_STATUS_ERROR_ALLOCATION_FAILED);
    }
    encoder->device = -1;
    encoder->shape = *shape;
    encoder->config = VA_INVALID_ID;
    encoder->context = VA_INVALID_ID;
    encoder->coded = VA_INVALID_ID;
    for (int index = 0; index < SURFACES; index++) {
        encoder->surfaces[index] = VA_INVALID_SURFACE;
    }
    if (!load(&encoder->library)) {
        unload(&encoder->library);
        free(encoder);
        return fail(STEP_LIBRARY, 0);
    }
    struct failure last = fail(STEP_DEVICE, 0);
    for (int number = 128; number < 144; number++) {
        char path[32];
        snprintf(path, sizeof path, "/dev/dri/renderD%d", number);
        if (access(path, F_OK) != 0) {
            continue;
        }
        last = try_device(encoder, path);
        if (last.step == 0) {
            *profile = encoder->profile == VAProfileH264High   ? 0
                       : encoder->profile == VAProfileH264Main ? 1
                                                               : 2;
            *opened = encoder;
            return last;
        }
        reset(encoder);
    }
    artisan_encoder_close(encoder);
    return last;
}

static void copy_planes(uint8_t *base, const VAImage *image, const struct shape *shape,
                        const struct planes *planes) {
    uint32_t tall = (shape->height + 15) & ~15U;
    if (tall > image->height) {
        tall = image->height;
    }
    for (uint32_t y = 0; y < tall; y++) {
        uint32_t from = y < shape->height ? y : shape->height - 1;
        uint8_t *row = base + image->offsets[0] + (size_t)y * image->pitches[0];
        const uint8_t *source = planes->luma + (size_t)from * shape->width;
        memcpy(row, source, shape->width);
        if (image->width > shape->width) {
            memset(row + shape->width, source[shape->width - 1], image->width - shape->width);
        }
    }
    uint32_t half = shape->width / 2;
    for (uint32_t y = 0; y < tall / 2; y++) {
        uint32_t from = y < shape->height / 2 ? y : shape->height / 2 - 1;
        uint8_t *row = base + image->offsets[1] + (size_t)y * image->pitches[1];
        const uint8_t *blue = planes->blue + (size_t)from * half;
        const uint8_t *red = planes->red + (size_t)from * half;
        for (uint32_t x = 0; x < half; x++) {
            row[2 * x] = blue[x];
            row[2 * x + 1] = red[x];
        }
        for (uint32_t x = half; x < image->width / 2U; x++) {
            row[2 * x] = blue[half - 1];
            row[2 * x + 1] = red[half - 1];
        }
    }
}

static VAStatus upload(struct artisan_encoder *encoder, const struct planes *planes) {
    struct library *va = &encoder->library;
    VASurfaceID input = encoder->surfaces[0];
    VAImage image;
    int derived = 1;
    VAStatus status = va->DeriveImage(encoder->display, input, &image);
    if (status == VA_STATUS_SUCCESS && image.format.fourcc != VA_FOURCC_NV12) {
        va->DestroyImage(encoder->display, image.image_id);
        status = VA_STATUS_ERROR_INVALID_IMAGE_FORMAT;
    }
    if (status != VA_STATUS_SUCCESS) {
        derived = 0;
        VAImageFormat format = {
            .fourcc = VA_FOURCC_NV12, .byte_order = VA_LSB_FIRST, .bits_per_pixel = 12};
        status = va->CreateImage(encoder->display, &format,
                                 (int)((encoder->shape.width + 15) & ~15U),
                                 (int)((encoder->shape.height + 15) & ~15U), &image);
        if (status != VA_STATUS_SUCCESS) {
            return status;
        }
    }
    void *base;
    status = va->MapBuffer(encoder->display, image.buf, &base);
    if (status == VA_STATUS_SUCCESS) {
        copy_planes(base, &image, &encoder->shape, planes);
        status = va->UnmapBuffer(encoder->display, image.buf);
    }
    if (status == VA_STATUS_SUCCESS && !derived) {
        status = va->PutImage(encoder->display, input, image.image_id, 0, 0, image.width,
                              image.height, 0, 0, image.width, image.height);
    }
    VAStatus released = va->DestroyImage(encoder->display, image.image_id);
    return status != VA_STATUS_SUCCESS ? status : released;
}

struct batch {
    VABufferID buffers[24];
    int count;
    VAStatus status;
};

static void add(struct artisan_encoder *encoder, struct batch *batch, VABufferType type,
                const void *data, size_t size) {
    if (batch->status != VA_STATUS_SUCCESS) {
        return;
    }
    batch->status = encoder->library.CreateBuffer(
        encoder->display, encoder->context, type, (unsigned int)size, 1, (void *)(uintptr_t)data,
        &batch->buffers[batch->count]);
    if (batch->status == VA_STATUS_SUCCESS) {
        batch->count++;
    }
}

static void add_header(struct artisan_encoder *encoder, struct batch *batch, uint32_t type,
                       const struct header *header) {
    VAEncPackedHeaderParameterBuffer about = {
        .type = type,
        .bit_length = header->bits,
        .has_emulation_bytes = 1,
    };
    add(encoder, batch, VAEncPackedHeaderParameterBufferType, &about, sizeof about);
    add(encoder, batch, VAEncPackedHeaderDataBufferType, header->bytes, header->length);
}

static void add_control(struct artisan_encoder *encoder, struct batch *batch,
                        VAEncMiscParameterType type, const void *data, size_t size) {
    uint8_t bytes[sizeof(VAEncMiscParameterBuffer) + 128] __attribute__((aligned(8))) = {0};
    VAEncMiscParameterBuffer *buffer = (VAEncMiscParameterBuffer *)bytes;
    buffer->type = type;
    memcpy(buffer->data, data, size);
    add(encoder, batch, VAEncMiscParameterBufferType, bytes,
        sizeof(VAEncMiscParameterBuffer) + size);
}

static void add_rate(struct artisan_encoder *encoder, struct batch *batch) {
    if (encoder->control != VA_RC_CBR && encoder->control != VA_RC_VBR) {
        return;
    }
    uint32_t rate = encoder->shape.rate;
    uint32_t peak = encoder->control == VA_RC_VBR ? rate + rate / 2 : rate;
    VAEncMiscParameterRateControl control = {
        .bits_per_second = peak,
        .target_percentage = (uint32_t)((uint64_t)rate * 100 / peak),
        .window_size = 500,
        .initial_qp = 26,
        .min_qp = 14,
    };
    control.rc_flags.bits.disable_frame_skip = 1;
    control.rc_flags.bits.disable_bit_stuffing = 1;
    add_control(encoder, batch, VAEncMiscParameterTypeRateControl, &control, sizeof control);
    VAEncMiscParameterHRD window = {
        .buffer_size = peak / 2,
        .initial_buffer_fullness = peak / 4,
    };
    add_control(encoder, batch, VAEncMiscParameterTypeHRD, &window, sizeof window);
    VAEncMiscParameterFrameRate pace = {.framerate = 60};
    add_control(encoder, batch, VAEncMiscParameterTypeFrameRate, &pace, sizeof pace);
}

static void add_sequence(struct artisan_encoder *encoder, struct batch *batch) {
    const struct shape *shape = &encoder->shape;
    VAEncSequenceParameterBufferH264 sequence = {
        .level_idc = (uint8_t)shape->level,
        .intra_period = 1U << 20,
        .intra_idr_period = 1U << 20,
        .ip_period = 1,
        .bits_per_second = shape->rate,
        .max_num_ref_frames = 1,
        .picture_width_in_mbs = (uint16_t)((shape->width + 15) / 16),
        .picture_height_in_mbs = (uint16_t)((shape->height + 15) / 16),
        .num_units_in_tick = 1,
        .time_scale = 120,
    };
    sequence.seq_fields.bits.chroma_format_idc = 1;
    sequence.seq_fields.bits.frame_mbs_only_flag = 1;
    sequence.seq_fields.bits.direct_8x8_inference_flag = 1;
    sequence.seq_fields.bits.log2_max_frame_num_minus4 = 4;
    sequence.seq_fields.bits.log2_max_pic_order_cnt_lsb_minus4 = 4;
    uint32_t right = (sequence.picture_width_in_mbs * 16U - shape->width) / 2;
    uint32_t bottom = (sequence.picture_height_in_mbs * 16U - shape->height) / 2;
    sequence.frame_cropping_flag = right > 0 || bottom > 0;
    sequence.frame_crop_right_offset = right;
    sequence.frame_crop_bottom_offset = bottom;
    add(encoder, batch, VAEncSequenceParameterBufferType, &sequence, sizeof sequence);
}

static VAPictureH264 nothing(void) {
    return (VAPictureH264){
        .picture_id = VA_INVALID_SURFACE,
        .flags = VA_PICTURE_H264_INVALID,
    };
}

static void add_picture(struct artisan_encoder *encoder, struct batch *batch,
                        const struct order *order, VAPictureH264 before) {
    VAEncPictureParameterBufferH264 picture = {
        .CurrPic =
            {
                .picture_id = encoder->surfaces[INPUTS + encoder->current],
                .frame_idx = order->frame,
                .flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE,
                .TopFieldOrderCnt = order->order,
                .BottomFieldOrderCnt = order->order,
            },
        .coded_buf = encoder->coded,
        .frame_num = order->frame,
        .pic_init_qp = 26,
    };
    for (int index = 0; index < 16; index++) {
        picture.ReferenceFrames[index] = nothing();
    }
    if (!order->key) {
        picture.ReferenceFrames[0] = before;
    }
    picture.pic_fields.bits.idr_pic_flag = order->key ? 1 : 0;
    picture.pic_fields.bits.reference_pic_flag = 1;
    picture.pic_fields.bits.entropy_coding_mode_flag =
        encoder->profile != VAProfileH264ConstrainedBaseline;
    picture.pic_fields.bits.transform_8x8_mode_flag = encoder->profile == VAProfileH264High;
    picture.pic_fields.bits.deblocking_filter_control_present_flag = 1;
    add(encoder, batch, VAEncPictureParameterBufferType, &picture, sizeof picture);
}

static void add_slice(struct artisan_encoder *encoder, struct batch *batch,
                      const struct order *order, VAPictureH264 before) {
    const struct shape *shape = &encoder->shape;
    VAEncSliceParameterBufferH264 slice = {
        .num_macroblocks = ((shape->width + 15) / 16) * ((shape->height + 15) / 16),
        .macroblock_info = VA_INVALID_ID,
        .slice_type = order->key ? 7 : 5,
        .idr_pic_id = order->number,
        .pic_order_cnt_lsb = order->order,
        .direct_spatial_mv_pred_flag = 1,
    };
    for (int index = 0; index < 32; index++) {
        slice.RefPicList0[index] = nothing();
        slice.RefPicList1[index] = nothing();
    }
    if (!order->key) {
        slice.RefPicList0[0] = before;
    }
    add(encoder, batch, VAEncSliceParameterBufferType, &slice, sizeof slice);
}

static struct failure collect(struct artisan_encoder *encoder,
                              void (*take)(void *, const uint8_t *, size_t), void *into) {
    struct library *va = &encoder->library;
    VAStatus status = va->SyncSurface(encoder->display, encoder->surfaces[0]);
    if (status != VA_STATUS_SUCCESS) {
        return fail(STEP_ENCODE, status);
    }
    void *mapped;
    status = va->MapBuffer(encoder->display, encoder->coded, &mapped);
    if (status != VA_STATUS_SUCCESS) {
        return fail(STEP_RESULT, status);
    }
    uint32_t flags = 0;
    for (VACodedBufferSegment *segment = mapped; segment != NULL; segment = segment->next) {
        flags |= segment->status;
        take(into, segment->buf, segment->size);
    }
    status = va->UnmapBuffer(encoder->display, encoder->coded);
    if (status == VA_STATUS_SUCCESS && (flags & VA_CODED_BUF_STATUS_SLICE_OVERFLOW_MASK)) {
        status = VA_STATUS_ERROR_ENCODING_ERROR;
    }
    return fail(status == VA_STATUS_SUCCESS ? 0 : STEP_RESULT, status);
}

struct failure artisan_encoder_encode(struct artisan_encoder *encoder, const struct planes *planes,
                                      const struct order *order,
                                      void (*take)(void *, const uint8_t *, size_t), void *into) {
    struct library *va = &encoder->library;
    VAStatus status = upload(encoder, planes);
    if (status != VA_STATUS_SUCCESS) {
        return fail(STEP_UPLOAD, status);
    }
    VAPictureH264 before = {
        .picture_id = encoder->surfaces[INPUTS + (encoder->current ^ 1U)],
        .frame_idx = order->previous,
        .flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE,
        .TopFieldOrderCnt = order->previous_order,
        .BottomFieldOrderCnt = order->previous_order,
    };
    struct batch batch = {.status = VA_STATUS_SUCCESS};
    if (order->key) {
        add_sequence(encoder, &batch);
        add_rate(encoder, &batch);
        if (encoder->packed & VA_ENC_PACKED_HEADER_SEQUENCE) {
            add_header(encoder, &batch, VAEncPackedHeaderSequence, &order->sequence);
        }
    }
    add_picture(encoder, &batch, order, before);
    if (order->key && encoder->packed & VA_ENC_PACKED_HEADER_PICTURE) {
        add_header(encoder, &batch, VAEncPackedHeaderPicture, &order->picture);
    }
    if (encoder->packed & VA_ENC_PACKED_HEADER_SLICE) {
        add_header(encoder, &batch, VAEncPackedHeaderSlice, &order->slice);
    }
    add_slice(encoder, &batch, order, before);
    struct failure failure = fail(0, VA_STATUS_SUCCESS);
    if (batch.status != VA_STATUS_SUCCESS) {
        failure = fail(STEP_PARAMETERS, batch.status);
    } else {
        status = va->BeginPicture(encoder->display, encoder->context, encoder->surfaces[0]);
        if (status == VA_STATUS_SUCCESS) {
            status = va->RenderPicture(encoder->display, encoder->context, batch.buffers,
                                       batch.count);
            VAStatus ended = va->EndPicture(encoder->display, encoder->context);
            status = status != VA_STATUS_SUCCESS ? status : ended;
        }
        failure = status == VA_STATUS_SUCCESS ? collect(encoder, take, into)
                                              : fail(STEP_ENCODE, status);
    }
    for (int index = 0; index < batch.count; index++) {
        va->DestroyBuffer(encoder->display, batch.buffers[index]);
    }
    if (failure.step == 0) {
        encoder->current ^= 1U;
    }
    return failure;
}
