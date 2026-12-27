/*
 * The ifpdf-jpx shim over OpenJPEG 2.5.4.
 *
 * The stream is from memory; OpenJPEG messages are collected into the report (errors into
 * message, warnings — the first 16 and a count); the memory budget — the counting
 * allocator alloc.c. OpenJPEG types do not leave this file:
 * the flat pdfe_jpx_* structures go outside.
*/
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "openjpeg.h"

void pdfe_jpx_alloc_begin(uint64_t budget);
int pdfe_jpx_alloc_over(void);
uint64_t pdfe_jpx_alloc_peak(void);

#define PDFE_KIND_OK 0u
#define PDFE_KIND_MALFORMED 1u
#define PDFE_KIND_UNSUPPORTED 2u
#define PDFE_KIND_LIMIT 3u
#define PDFE_KIND_USAGE 4u

#define PDFE_WARNINGS 16
#define PDFE_TEXT 256

typedef struct {
    uint32_t kind;
    uint32_t warnings_len;
    uint64_t warning_count;
    uint64_t peak;
    char message[512];
    char warnings[PDFE_WARNINGS][PDFE_TEXT];
} pdfe_jpx_report;

typedef struct {
    uint32_t x0, y0, x1, y1;
    uint32_t numcomps;
    int32_t color_space;
    uint32_t icc_len;
    /* The nominal tile size and the number of tiles (T.800, A.5.1, B.3); by the header only. */
    uint32_t tdx, tdy, tw, th;
} pdfe_jpx_info;

typedef struct {
    uint32_t dx, dy, w, h, x0, y0, prec, sgnd, alpha;
} pdfe_jpx_comp;

typedef struct {
    const uint8_t *data;
    size_t len;
    size_t pos;
} pdfe_source;

static OPJ_SIZE_T pdfe_read(void *buffer, OPJ_SIZE_T size, void *user)
{
    pdfe_source *src = (pdfe_source *)user;
    size_t left = src->len - src->pos;
    size_t n = size < left ? size : left;
    if (n == 0) {
        return (OPJ_SIZE_T)-1;
    }
    memcpy(buffer, src->data + src->pos, n);
    src->pos += n;
    return n;
}

static OPJ_OFF_T pdfe_skip(OPJ_OFF_T count, void *user)
{
    pdfe_source *src = (pdfe_source *)user;
    if (count < 0) {
        size_t back = (size_t)(-count);
        if (back > src->pos) {
            return -1;
        }
        src->pos -= back;
        return count;
    }
    if ((uint64_t)count > (uint64_t)(src->len - src->pos)) {
        OPJ_OFF_T moved = (OPJ_OFF_T)(src->len - src->pos);
        src->pos = src->len;
        return moved;
    }
    src->pos += (size_t)count;
    return count;
}

static OPJ_BOOL pdfe_seek(OPJ_OFF_T to, void *user)
{
    pdfe_source *src = (pdfe_source *)user;
    if (to < 0 || (uint64_t)to > (uint64_t)src->len) {
        return OPJ_FALSE;
    }
    src->pos = (size_t)to;
    return OPJ_TRUE;
}

static void pdfe_copy_text(char *dst, size_t cap, const char *msg)
{
    size_t n = strlen(msg);
    while (n > 0 && (msg[n - 1] == '\n' || msg[n - 1] == '\r')) {
        n--;
    }
    if (n >= cap) {
        n = cap - 1;
    }
    memcpy(dst, msg, n);
    dst[n] = '\0';
}

static void pdfe_on_error(const char *msg, void *user)
{
    pdfe_jpx_report *report = (pdfe_jpx_report *)user;
    size_t used = strlen(report->message);
    if (used == 0) {
        pdfe_copy_text(report->message, sizeof(report->message), msg);
    } else if (used + 3 < sizeof(report->message)) {
        report->message[used] = ';';
        report->message[used + 1] = ' ';
        pdfe_copy_text(report->message + used + 2, sizeof(report->message) - used - 2, msg);
    }
}

static void pdfe_on_warning(const char *msg, void *user)
{
    pdfe_jpx_report *report = (pdfe_jpx_report *)user;
    if (report->warnings_len < PDFE_WARNINGS) {
        pdfe_copy_text(report->warnings[report->warnings_len], PDFE_TEXT, msg);
        report->warnings_len++;
    }
    report->warning_count++;
}

static void pdfe_on_info(const char *msg, void *user)
{
    (void)msg;
    (void)user;
}

typedef struct {
    opj_codec_t *codec;
    opj_stream_t *stream;
    opj_image_t *image;
    pdfe_source source;
} pdfe_session;

static void pdfe_close(pdfe_session *s)
{
    if (s->image != NULL) {
        opj_image_destroy(s->image);
        s->image = NULL;
    }
    if (s->stream != NULL) {
        opj_stream_destroy(s->stream);
        s->stream = NULL;
    }
    if (s->codec != NULL) {
        opj_destroy_codec(s->codec);
        s->codec = NULL;
    }
}

static void pdfe_fail(pdfe_jpx_report *report, uint32_t kind, const char *fallback)
{
    if (pdfe_jpx_alloc_over()) {
        report->kind = PDFE_KIND_LIMIT;
        if (report->message[0] == '\0') {
            pdfe_copy_text(report->message, sizeof(report->message), "codec_memory: OpenJPEG memory budget exceeded");
        } else {
            char text[512];
            snprintf(text, sizeof(text), "codec_memory: OpenJPEG memory budget exceeded (%s)", report->message);
            pdfe_copy_text(report->message, sizeof(report->message), text);
        }
        return;
    }
    report->kind = kind;
    if (report->message[0] == '\0') {
        pdfe_copy_text(report->message, sizeof(report->message), fallback);
    }
}

/* Start: codec, stream, header. 0 — success. */
static int pdfe_open(pdfe_session *s, const uint8_t *data, size_t len, int is_jp2, int raw_palette,
                     int strict, pdfe_jpx_report *report)
{
    opj_dparameters_t params;
    memset(s, 0, sizeof(*s));
    s->source.data = data;
    s->source.len = len;
    s->codec = opj_create_decompress(is_jp2 ? OPJ_CODEC_JP2 : OPJ_CODEC_J2K);
    if (s->codec == NULL) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: codec not created");
        return -1;
    }
    opj_set_error_handler(s->codec, pdfe_on_error, report);
    opj_set_warning_handler(s->codec, pdfe_on_warning, report);
    opj_set_info_handler(s->codec, pdfe_on_info, report);
    opj_set_default_decoder_parameters(&params);
    if (raw_palette) {
        params.flags |= OPJ_DPARAMETERS_IGNORE_PCLR_CMAP_CDEF_FLAG;
    }
    if (!opj_setup_decoder(s->codec, &params)) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: opj_setup_decoder");
        return -1;
    }
    /* Strict mode is on by default in OpenJPEG 2.5.4 (j2k.c, opj_j2k_create_decompress).
     * A call with OPJ_TRUE also switches off the TPsot==TNsot fix (j2k.c,
     * opj_j2k_decoder_set_strict_mode); reference Z1 does not call it. So the call is made only
     * for the non-strict mode. */
    if (!strict && !opj_decoder_set_strict_mode(s->codec, OPJ_FALSE)) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: opj_decoder_set_strict_mode");
        return -1;
    }
    s->stream = opj_stream_create(65536, OPJ_TRUE);
    if (s->stream == NULL) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: stream not created");
        return -1;
    }
    opj_stream_set_user_data(s->stream, &s->source, NULL);
    opj_stream_set_user_data_length(s->stream, (OPJ_UINT64)len);
    opj_stream_set_read_function(s->stream, pdfe_read);
    opj_stream_set_skip_function(s->stream, pdfe_skip);
    opj_stream_set_seek_function(s->stream, pdfe_seek);
    if (!opj_read_header(s->stream, s->codec, &s->image) || s->image == NULL) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: header not read");
        return -1;
    }
    return 0;
}

static void pdfe_describe(const opj_image_t *image, pdfe_jpx_info *info, pdfe_jpx_comp *comps,
                          uint32_t cap)
{
    uint32_t i;
    info->x0 = image->x0;
    info->y0 = image->y0;
    info->x1 = image->x1;
    info->y1 = image->y1;
    info->numcomps = image->numcomps;
    info->color_space = (int32_t)image->color_space;
    info->icc_len = image->icc_profile_len;
    for (i = 0; i < image->numcomps && i < cap; i++) {
        const opj_image_comp_t *c = &image->comps[i];
        comps[i].dx = c->dx;
        comps[i].dy = c->dy;
        comps[i].w = c->w;
        comps[i].h = c->h;
        comps[i].x0 = c->x0;
        comps[i].y0 = c->y0;
        comps[i].prec = c->prec;
        comps[i].sgnd = c->sgnd;
        comps[i].alpha = c->alpha;
    }
}

int pdfe_jpx_read_header(const uint8_t *data, size_t len, int is_jp2, uint64_t budget,
                         pdfe_jpx_info *info, pdfe_jpx_comp *comps, uint32_t cap,
                         pdfe_jpx_report *report)
{
    pdfe_session s;
    opj_codestream_info_v2_t *cstr;
    memset(report, 0, sizeof(*report));
    pdfe_jpx_alloc_begin(budget);
    if (pdfe_open(&s, data, len, is_jp2, 1, 1, report) != 0) {
        pdfe_close(&s);
        report->peak = pdfe_jpx_alloc_peak();
        return -1;
    }
    /* The peak of reading the header alone, before the tile size is asked for. */
    report->peak = pdfe_jpx_alloc_peak();
    pdfe_describe(s.image, info, comps, cap);
    cstr = opj_get_cstr_info(s.codec);
    if (cstr == NULL) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: opj_get_cstr_info");
        pdfe_close(&s);
        return -1;
    }
    info->tdx = cstr->tdx;
    info->tdy = cstr->tdy;
    info->tw = cstr->tw;
    info->th = cstr->th;
    opj_destroy_cstr_info(&cstr);
    pdfe_close(&s);
    return 0;
}

/* Decompression; `component` not NULL: of that codestream component alone, which OpenJPEG gives
 * without pclr, cmap, cdef and the component transform. The result is an OpenJPEG image (freed by
 * pdfe_jpx_release) or NULL. */
void *pdfe_jpx_decode(const uint8_t *data, size_t len, int is_jp2, uint64_t budget,
                      int raw_palette, int strict, const uint32_t *component, pdfe_jpx_info *info, pdfe_jpx_comp *comps,
                      uint32_t cap, pdfe_jpx_report *report)
{
    pdfe_session s;
    opj_image_t *image;
    memset(report, 0, sizeof(*report));
    pdfe_jpx_alloc_begin(budget);
    if (pdfe_open(&s, data, len, is_jp2, raw_palette, strict, report) != 0) {
        pdfe_close(&s);
        report->peak = pdfe_jpx_alloc_peak();
        return NULL;
    }
    if (component != NULL && !opj_set_decoded_components(s.codec, 1, component, OPJ_FALSE)) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: opj_set_decoded_components");
        pdfe_close(&s);
        report->peak = pdfe_jpx_alloc_peak();
        return NULL;
    }
    if (!opj_decode(s.codec, s.stream, s.image) || !opj_end_decompress(s.codec, s.stream)) {
        pdfe_fail(report, PDFE_KIND_MALFORMED, "OpenJPEG: decompression failed");
        pdfe_close(&s);
        report->peak = pdfe_jpx_alloc_peak();
        return NULL;
    }
    pdfe_describe(s.image, info, comps, cap);
    image = s.image;
    s.image = NULL;
    pdfe_close(&s);
    report->peak = pdfe_jpx_alloc_peak();
    return image;
}

/* The samples of a component, w·h == len of them, alive until pdfe_jpx_release; NULL: no data. */
const int32_t *pdfe_jpx_plane(const void *handle, uint32_t comp, size_t len)
{
    const opj_image_t *image = (const opj_image_t *)handle;
    const opj_image_comp_t *c;
    if (image == NULL || comp >= image->numcomps) {
        return NULL;
    }
    c = &image->comps[comp];
    if (c->data == NULL || (uint64_t)c->w * (uint64_t)c->h != (uint64_t)len) {
        return NULL;
    }
    return c->data;
}

void pdfe_jpx_release(void *handle)
{
    if (handle != NULL) {
        opj_image_destroy((opj_image_t *)handle);
    }
}
