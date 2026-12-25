#include <dlfcn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef void *Handle;
typedef unsigned int Enum;

enum {
    EGL_DISPLAY_EXTENSIONS = 0x3055,
    EGL_PLATFORM_DEVICE = 0x313F,
    EGL_API_ES = 0x30A0,
    EGL_CLIENT_VERSION = 0x3098,
    EGL_TERMINATOR = 0x3038,
    EGL_DMA_BUF = 0x3270,
    EGL_IMAGE_WIDTH = 0x3057,
    EGL_IMAGE_HEIGHT = 0x3056,
    EGL_FOURCC = 0x3271,
    EGL_YUV_MATRIX = 0x327B,
    EGL_YUV_RANGE = 0x327C,
    EGL_ITU_601 = 0x327F,
    EGL_ITU_709 = 0x3280,
    EGL_ITU_2020 = 0x3281,
    EGL_RANGE_FULL = 0x3282,
    EGL_RANGE_NARROW = 0x3283,
};

enum {
    GL_TRIANGLE_STRIP = 0x0005,
    GL_ONE = 1,
    GL_ONE_MINUS_SRC_ALPHA = 0x0303,
    GL_BLEND = 0x0BE2,
    GL_TEXTURE_2D = 0x0DE1,
    GL_UNSIGNED_BYTE = 0x1401,
    GL_FLOAT = 0x1406,
    GL_RGBA = 0x1908,
    GL_RENDERER = 0x1F01,
    GL_LINEAR = 0x2601,
    GL_TEXTURE_MAG_FILTER = 0x2800,
    GL_TEXTURE_MIN_FILTER = 0x2801,
    GL_TEXTURE_WRAP_S = 0x2802,
    GL_TEXTURE_WRAP_T = 0x2803,
    GL_CLAMP_TO_EDGE = 0x812F,
    GL_COLOR_BUFFER_BIT = 0x4000,
    GL_FRAGMENT_SHADER = 0x8B30,
    GL_VERTEX_SHADER = 0x8B31,
    GL_COMPILE_STATUS = 0x8B81,
    GL_LINK_STATUS = 0x8B82,
    GL_FRAMEBUFFER = 0x8D40,
    GL_COLOR_ATTACHMENT0 = 0x8CE0,
    GL_FRAMEBUFFER_COMPLETE = 0x8CD5,
    GL_TEXTURE_EXTERNAL = 0x8D65,
};

enum {
    STEP_LIBRARY = 1,
    STEP_DEVICE,
    STEP_CONTEXT,
    STEP_PROGRAM,
    STEP_TARGET,
    STEP_IMPORT,
    STEP_DRAW,
};

struct layer {
    int32_t memory[4];
    uint32_t offsets[4];
    uint32_t pitches[4];
    uint32_t planes;
    uint32_t format;
    uint32_t width;
    uint32_t height;
    uint64_t modifier;
    int32_t tiled;
    int32_t matrix;
    int32_t full_range;
    int32_t blend;
    float alpha;
    float corners[8];
    float samples[8];
};

struct egl {
    Handle library;
    void *(*GetProcAddress)(const char *);
    const char *(*QueryString)(Handle, int);
    unsigned int (*Initialize)(Handle, int *, int *);
    unsigned int (*Terminate)(Handle);
    unsigned int (*BindAPI)(Enum);
    Handle (*CreateContext)(Handle, Handle, Handle, const int *);
    unsigned int (*DestroyContext)(Handle, Handle);
    unsigned int (*MakeCurrent)(Handle, Handle, Handle, Handle);
    int (*GetError)(void);
    unsigned int (*QueryDevices)(int, Handle *, int *);
    Handle (*GetPlatformDisplay)(Enum, void *, const int *);
    Handle (*CreateImage)(Handle, Handle, Enum, Handle, const int *);
    unsigned int (*DestroyImage)(Handle, Handle);
};

struct gl {
    Handle library;
    const char *(*GetString)(Enum);
    Enum (*GetError)(void);
    void (*GenTextures)(int, unsigned int *);
    void (*DeleteTextures)(int, const unsigned int *);
    void (*BindTexture)(Enum, unsigned int);
    void (*TexParameteri)(Enum, Enum, int);
    void (*TexImage2D)(Enum, int, int, int, int, int, Enum, Enum, const void *);
    void (*GenFramebuffers)(int, unsigned int *);
    void (*DeleteFramebuffers)(int, const unsigned int *);
    void (*BindFramebuffer)(Enum, unsigned int);
    void (*FramebufferTexture2D)(Enum, Enum, Enum, unsigned int, int);
    Enum (*CheckFramebufferStatus)(Enum);
    unsigned int (*CreateShader)(Enum);
    void (*ShaderSource)(unsigned int, int, const char *const *, const int *);
    void (*CompileShader)(unsigned int);
    void (*GetShaderiv)(unsigned int, Enum, int *);
    void (*DeleteShader)(unsigned int);
    unsigned int (*CreateProgram)(void);
    void (*AttachShader)(unsigned int, unsigned int);
    void (*BindAttribLocation)(unsigned int, unsigned int, const char *);
    void (*LinkProgram)(unsigned int);
    void (*GetProgramiv)(unsigned int, Enum, int *);
    void (*DeleteProgram)(unsigned int);
    int (*GetUniformLocation)(unsigned int, const char *);
    void (*UseProgram)(unsigned int);
    void (*Uniform1i)(int, int);
    void (*Uniform1f)(int, float);
    void (*VertexAttribPointer)(unsigned int, int, Enum, unsigned char, int, const void *);
    void (*EnableVertexAttribArray)(unsigned int);
    void (*Viewport)(int, int, int, int);
    void (*ClearColor)(float, float, float, float);
    void (*Clear)(unsigned int);
    void (*Enable)(Enum);
    void (*BlendFunc)(Enum, Enum);
    void (*DrawArrays)(Enum, int, int);
    void (*ReadPixels)(int, int, int, int, Enum, Enum, void *);
    void (*ImageTarget)(Enum, void *);
};

struct artisan_renderer {
    struct egl egl;
    struct gl gl;
    Handle display;
    Handle context;
    unsigned int program;
    unsigned int texture;
    unsigned int framebuffer;
    int opaque;
    int coverage;
    int alpha;
    uint32_t width;
    uint32_t height;
};

static const char vertex_source[] =
    "attribute vec2 corner;\n"
    "attribute vec2 sample;\n"
    "varying vec2 place;\n"
    "void main() { place = sample; gl_Position = vec4(corner, 0.0, 1.0); }\n";

static const char fragment_source[] =
    "#extension GL_OES_EGL_image_external : require\n"
    "precision highp float;\n"
    "varying vec2 place;\n"
    "uniform samplerExternalOES picture;\n"
    "uniform int opaque;\n"
    "uniform int coverage;\n"
    "uniform float alpha;\n"
    "void main() {\n"
    "  vec4 color = texture2D(picture, place);\n"
    "  if (opaque == 1) { color.a = 1.0; }\n"
    "  if (coverage == 1) { color.rgb *= color.a; }\n"
    "  color *= alpha;\n"
    "  gl_FragColor = vec4(color.bgr, color.a);\n"
    "}\n";

static int load(struct artisan_renderer *renderer) {
    struct egl *egl = &renderer->egl;
    struct gl *gl = &renderer->gl;
    egl->library = dlopen("libEGL.so.1", RTLD_NOW | RTLD_LOCAL);
    gl->library = dlopen("libGLESv2.so.2", RTLD_NOW | RTLD_LOCAL);
    if (egl->library == NULL || gl->library == NULL) {
        return 0;
    }
    int complete = 1;
#define EGL(name)                                                 \
    do {                                                          \
        *(void **)&egl->name = dlsym(egl->library, "egl" #name);  \
        complete = complete && egl->name != NULL;                 \
    } while (0)
#define GL(name)                                                  \
    do {                                                          \
        *(void **)&gl->name = dlsym(gl->library, "gl" #name);     \
        complete = complete && gl->name != NULL;                  \
    } while (0)
    EGL(GetProcAddress);
    EGL(QueryString);
    EGL(Initialize);
    EGL(Terminate);
    EGL(BindAPI);
    EGL(CreateContext);
    EGL(DestroyContext);
    EGL(MakeCurrent);
    EGL(GetError);
    GL(GetString);
    GL(GetError);
    GL(GenTextures);
    GL(DeleteTextures);
    GL(BindTexture);
    GL(TexParameteri);
    GL(TexImage2D);
    GL(GenFramebuffers);
    GL(DeleteFramebuffers);
    GL(BindFramebuffer);
    GL(FramebufferTexture2D);
    GL(CheckFramebufferStatus);
    GL(CreateShader);
    GL(ShaderSource);
    GL(CompileShader);
    GL(GetShaderiv);
    GL(DeleteShader);
    GL(CreateProgram);
    GL(AttachShader);
    GL(BindAttribLocation);
    GL(LinkProgram);
    GL(GetProgramiv);
    GL(DeleteProgram);
    GL(GetUniformLocation);
    GL(UseProgram);
    GL(Uniform1i);
    GL(Uniform1f);
    GL(VertexAttribPointer);
    GL(EnableVertexAttribArray);
    GL(Viewport);
    GL(ClearColor);
    GL(Clear);
    GL(Enable);
    GL(BlendFunc);
    GL(DrawArrays);
    GL(ReadPixels);
#undef EGL
#undef GL
    if (!complete) {
        return 0;
    }
    *(void **)&egl->QueryDevices = egl->GetProcAddress("eglQueryDevicesEXT");
    *(void **)&egl->GetPlatformDisplay = egl->GetProcAddress("eglGetPlatformDisplayEXT");
    *(void **)&egl->CreateImage = egl->GetProcAddress("eglCreateImageKHR");
    *(void **)&egl->DestroyImage = egl->GetProcAddress("eglDestroyImageKHR");
    *(void **)&gl->ImageTarget = egl->GetProcAddress("glEGLImageTargetTexture2DOES");
    return egl->QueryDevices != NULL && egl->GetPlatformDisplay != NULL &&
           egl->CreateImage != NULL && egl->DestroyImage != NULL && gl->ImageTarget != NULL;
}

static unsigned int compile(struct gl *gl, Enum kind, const char *source) {
    unsigned int shader = gl->CreateShader(kind);
    gl->ShaderSource(shader, 1, &source, NULL);
    gl->CompileShader(shader);
    int compiled = 0;
    gl->GetShaderiv(shader, GL_COMPILE_STATUS, &compiled);
    if (!compiled) {
        gl->DeleteShader(shader);
        return 0;
    }
    return shader;
}

static int prepare(struct artisan_renderer *renderer) {
    struct gl *gl = &renderer->gl;
    unsigned int vertex = compile(gl, GL_VERTEX_SHADER, vertex_source);
    unsigned int fragment = compile(gl, GL_FRAGMENT_SHADER, fragment_source);
    if (vertex == 0 || fragment == 0) {
        gl->DeleteShader(vertex);
        gl->DeleteShader(fragment);
        return 0;
    }
    renderer->program = gl->CreateProgram();
    gl->AttachShader(renderer->program, vertex);
    gl->AttachShader(renderer->program, fragment);
    gl->BindAttribLocation(renderer->program, 0, "corner");
    gl->BindAttribLocation(renderer->program, 1, "sample");
    gl->LinkProgram(renderer->program);
    gl->DeleteShader(vertex);
    gl->DeleteShader(fragment);
    int linked = 0;
    gl->GetProgramiv(renderer->program, GL_LINK_STATUS, &linked);
    renderer->opaque = gl->GetUniformLocation(renderer->program, "opaque");
    renderer->coverage = gl->GetUniformLocation(renderer->program, "coverage");
    renderer->alpha = gl->GetUniformLocation(renderer->program, "alpha");
    return linked;
}

static void leave(struct artisan_renderer *renderer) {
    renderer->egl.MakeCurrent(renderer->display, NULL, NULL, NULL);
}

static int enter(struct artisan_renderer *renderer) {
    renderer->egl.BindAPI(EGL_API_ES);
    return renderer->egl.MakeCurrent(renderer->display, NULL, NULL, renderer->context) != 0;
}

void artisan_renderer_close(struct artisan_renderer *renderer) {
    if (renderer->context != NULL) {
        if (enter(renderer)) {
            renderer->gl.DeleteProgram(renderer->program);
            renderer->gl.DeleteFramebuffers(1, &renderer->framebuffer);
            renderer->gl.DeleteTextures(1, &renderer->texture);
            leave(renderer);
        }
        renderer->egl.DestroyContext(renderer->display, renderer->context);
    }
    if (renderer->display != NULL) {
        renderer->egl.Terminate(renderer->display);
    }
    if (renderer->gl.library != NULL) {
        dlclose(renderer->gl.library);
    }
    if (renderer->egl.library != NULL) {
        dlclose(renderer->egl.library);
    }
    free(renderer);
}

int32_t artisan_renderer_open(int32_t index, struct artisan_renderer **opened, int32_t *software,
                              int32_t *count) {
    struct artisan_renderer *renderer = calloc(1, sizeof *renderer);
    if (renderer == NULL) {
        return STEP_CONTEXT;
    }
    int32_t step = STEP_LIBRARY;
    if (!load(renderer)) {
        goto failed;
    }
    struct egl *egl = &renderer->egl;
    Handle devices[16];
    int found = 0;
    step = STEP_DEVICE;
    if (!egl->QueryDevices(16, devices, &found)) {
        goto failed;
    }
    *count = found;
    if (index >= found) {
        goto failed;
    }
    renderer->display = egl->GetPlatformDisplay(EGL_PLATFORM_DEVICE, devices[index], NULL);
    if (renderer->display == NULL || !egl->Initialize(renderer->display, NULL, NULL)) {
        renderer->display = NULL;
        goto failed;
    }
    const char *extensions = egl->QueryString(renderer->display, EGL_DISPLAY_EXTENSIONS);
    if (extensions == NULL || strstr(extensions, "EGL_EXT_image_dma_buf_import") == NULL ||
        strstr(extensions, "EGL_KHR_surfaceless_context") == NULL ||
        strstr(extensions, "EGL_KHR_no_config_context") == NULL) {
        goto failed;
    }
    step = STEP_CONTEXT;
    const int version[] = {EGL_CLIENT_VERSION, 2, EGL_TERMINATOR};
    egl->BindAPI(EGL_API_ES);
    renderer->context = egl->CreateContext(renderer->display, NULL, NULL, version);
    if (renderer->context == NULL || !enter(renderer)) {
        goto failed;
    }
    step = STEP_PROGRAM;
    int ready = prepare(renderer);
    const char *name = renderer->gl.GetString(GL_RENDERER);
    *software = name == NULL || strstr(name, "llvmpipe") != NULL || strstr(name, "softpipe") != NULL;
    leave(renderer);
    if (!ready) {
        goto failed;
    }
    *opened = renderer;
    return 0;
failed:
    artisan_renderer_close(renderer);
    return step;
}

static int resize(struct artisan_renderer *renderer, uint32_t width, uint32_t height) {
    struct gl *gl = &renderer->gl;
    if (renderer->width != width || renderer->height != height) {
        gl->DeleteFramebuffers(1, &renderer->framebuffer);
        gl->DeleteTextures(1, &renderer->texture);
        gl->GenTextures(1, &renderer->texture);
        gl->BindTexture(GL_TEXTURE_2D, renderer->texture);
        gl->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        gl->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        gl->TexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, (int)width, (int)height, 0, GL_RGBA,
                       GL_UNSIGNED_BYTE, NULL);
        gl->GenFramebuffers(1, &renderer->framebuffer);
        gl->BindFramebuffer(GL_FRAMEBUFFER, renderer->framebuffer);
        gl->FramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                                 renderer->texture, 0);
        renderer->width = width;
        renderer->height = height;
    }
    gl->BindFramebuffer(GL_FRAMEBUFFER, renderer->framebuffer);
    return gl->CheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
}

static Handle import(struct artisan_renderer *renderer, const struct layer *layer) {
    static const int names[4][5] = {
        {0x3272, 0x3273, 0x3274, 0x3443, 0x3444},
        {0x3275, 0x3276, 0x3277, 0x3445, 0x3446},
        {0x3278, 0x3279, 0x327A, 0x3447, 0x3448},
        {0x3440, 0x3441, 0x3442, 0x3449, 0x344A},
    };
    static const int matrices[] = {EGL_ITU_601, EGL_ITU_709, EGL_ITU_2020};
    int attributes[64];
    int used = 0;
#define PUT(name, value)                  \
    do {                                  \
        attributes[used++] = (name);      \
        attributes[used++] = (int)(value); \
    } while (0)
    PUT(EGL_IMAGE_WIDTH, layer->width);
    PUT(EGL_IMAGE_HEIGHT, layer->height);
    PUT(EGL_FOURCC, layer->format);
    PUT(EGL_YUV_MATRIX, matrices[layer->matrix]);
    PUT(EGL_YUV_RANGE, layer->full_range ? EGL_RANGE_FULL : EGL_RANGE_NARROW);
    for (uint32_t plane = 0; plane < layer->planes; plane++) {
        PUT(names[plane][0], layer->memory[plane]);
        PUT(names[plane][1], layer->offsets[plane]);
        PUT(names[plane][2], layer->pitches[plane]);
        if (layer->tiled) {
            PUT(names[plane][3], (uint32_t)(layer->modifier & 0xffffffffU));
            PUT(names[plane][4], (uint32_t)(layer->modifier >> 32));
        }
    }
#undef PUT
    attributes[used] = EGL_TERMINATOR;
    return renderer->egl.CreateImage(renderer->display, NULL, EGL_DMA_BUF, NULL, attributes);
}

static int32_t draw(struct artisan_renderer *renderer, const struct layer *layer) {
    struct gl *gl = &renderer->gl;
    Handle image = import(renderer, layer);
    if (image == NULL) {
        return STEP_IMPORT;
    }
    unsigned int texture = 0;
    gl->GenTextures(1, &texture);
    gl->BindTexture(GL_TEXTURE_EXTERNAL, texture);
    gl->TexParameteri(GL_TEXTURE_EXTERNAL, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    gl->TexParameteri(GL_TEXTURE_EXTERNAL, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    gl->TexParameteri(GL_TEXTURE_EXTERNAL, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    gl->TexParameteri(GL_TEXTURE_EXTERNAL, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    gl->ImageTarget(GL_TEXTURE_EXTERNAL, image);
    int32_t step = gl->GetError() == 0 ? 0 : STEP_IMPORT;
    if (step == 0) {
        gl->Uniform1i(renderer->opaque, layer->blend == 2);
        gl->Uniform1i(renderer->coverage, layer->blend == 1);
        gl->Uniform1f(renderer->alpha, layer->alpha);
        gl->VertexAttribPointer(0, 2, GL_FLOAT, 0, 0, layer->corners);
        gl->VertexAttribPointer(1, 2, GL_FLOAT, 0, 0, layer->samples);
        gl->EnableVertexAttribArray(0);
        gl->EnableVertexAttribArray(1);
        gl->DrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        step = gl->GetError() == 0 ? 0 : STEP_DRAW;
    }
    gl->DeleteTextures(1, &texture);
    renderer->egl.DestroyImage(renderer->display, image);
    return step;
}

int32_t artisan_renderer_draw(struct artisan_renderer *renderer, const struct layer *layers,
                              uint32_t count, uint32_t width, uint32_t height, float background,
                              uint8_t *pixels) {
    if (!enter(renderer)) {
        return STEP_CONTEXT;
    }
    struct gl *gl = &renderer->gl;
    while (gl->GetError() != 0) {
    }
    int32_t step = resize(renderer, width, height) ? 0 : STEP_TARGET;
    if (step == 0) {
        gl->Viewport(0, 0, (int)width, (int)height);
        gl->ClearColor(0.0F, 0.0F, 0.0F, background);
        gl->Clear(GL_COLOR_BUFFER_BIT);
        gl->UseProgram(renderer->program);
        gl->Enable(GL_BLEND);
        gl->BlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    }
    for (uint32_t index = 0; index < count && step == 0; index++) {
        step = draw(renderer, &layers[index]);
    }
    if (step == 0) {
        gl->ReadPixels(0, 0, (int)width, (int)height, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
        step = gl->GetError() == 0 ? 0 : STEP_DRAW;
    }
    leave(renderer);
    return step;
}
