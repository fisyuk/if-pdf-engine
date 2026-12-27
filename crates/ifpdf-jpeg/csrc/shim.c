/*
 * The ifpdf-jpeg shim over libjpeg-turbo 3.2.1 — the only thing Rust calls.
 * There is no global mutable state.
 *
 * libjpeg errors: our own error_exit formats the message and does a longjmp to
 * the setjmp in the same shim function that called libjpeg. Between setjmp and
 * longjmp there are no Rust frames; the only calls into Rust are the memory layer's
 * allocation pair (csrc/jmemcount.c), which returns before libjpeg raises an error. After an error the
 * libjpeg object is destroyed (jpeg_destroy_*).
 *
 * Decompression goes in steps: the header and the output dimensions, then Rust checks the
 * precision and the size, then jpeg_start_decompress, then Rust allocates the buffer, then the
 * rows. Each step is a function of its own with its own setjmp.
*/

#include <limits.h>
#include <setjmp.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define JPEG_INTERNALS /* jpegint.h: cinfo->master->lossless */
#include "jpeglib.h"
#include "count.h"

/* The layout of Report in src/ffi.rs is fixed by the number 200. Checked by the
   preprocessor, not by _Static_assert: MSVC in C mode without /std:c11 does not know
   it. */
#if JMSG_LENGTH_MAX != 200
#error "JMSG_LENGTH_MAX != 200: update MSG in src/ffi.rs"
#endif

/* Limit of the compression output: the size is passed in an unsigned long (jpeg_mem_dest,
   term_mem_destination, jdatadst.c:196), on Windows that is 32 bits, and an output
   larger than ULONG_MAX would be truncated silently. */
#if ULONG_MAX < SIZE_MAX
#define PDFE_JPEG_OUT_CAP ((size_t)ULONG_MAX)
#else
#define PDFE_JPEG_OUT_CAP SIZE_MAX
#endif

/* Result kinds; the same numbers in src/ffi.rs. */
#define PDFE_JPEG_OK 0
#define PDFE_JPEG_MALFORMED 1
#define PDFE_JPEG_UNSUPPORTED 2
#define PDFE_JPEG_LIMIT 3
#define PDFE_JPEG_USAGE 4

/* Colours; the same numbers in src/ffi.rs. */
#define PDFE_COLOR_UNKNOWN 0
#define PDFE_COLOR_GRAY 1
#define PDFE_COLOR_YCBCR 2
#define PDFE_COLOR_RGB 3
#define PDFE_COLOR_CMYK 4
#define PDFE_COLOR_YCCK 5

#define PDFE_WARNINGS 16

typedef struct {
  int32_t kind;
  int32_t msg_code;
  char message[JMSG_LENGTH_MAX];
  uint64_t warning_count;
  int32_t warnings_stored;
  char warnings[PDFE_WARNINGS][JMSG_LENGTH_MAX];
  /* The codes of all warnings (msg_code, one bit per code 0…255): gs tells a truncation by the code
     JWRN_JPEG_EOF, not by the text. */
  uint64_t warning_codes[4];
  /* 1: jpeg_finish_decompress met a fault after the last row, message is its text; the kind stays
     PDFE_JPEG_OK. */
  int32_t finish_fault;
} pdfe_jpeg_report;

typedef struct {
  uint32_t width;
  uint32_t height;
  int32_t components;
  int32_t precision;
  int32_t color;
  int32_t jfif;
  int32_t adobe;
  int32_t adobe_transform;
  int32_t progressive;
  int32_t arithmetic;
  int32_t lossless;
  uint32_t out_width;
  uint32_t out_height;
  int32_t out_components;
  int32_t out_color;
} pdfe_jpeg_header;

typedef struct {
  struct jpeg_error_mgr pub; /* first: cinfo->err points here */
  jmp_buf jump;
  int limit_hit; /* the shim's own limit: scans or the output size */
  pdfe_jpeg_report *report;
} pdfe_jpeg_error;

typedef struct {
  struct jpeg_progress_mgr pub; /* first: cinfo->progress points here */
  pdfe_jpeg_error *err;
  unsigned int max_scans;
} pdfe_jpeg_progress;

/* ---- errors and warnings -------------------------------------------- */

static void on_error_exit(j_common_ptr cinfo) {
  pdfe_jpeg_error *err = (pdfe_jpeg_error *)cinfo->err;
  err->report->msg_code = err->pub.msg_code;
  (*err->pub.format_message)(cinfo, err->report->message);
  longjmp(err->jump, 1);
}

static void on_emit_message(j_common_ptr cinfo, int level) {
  pdfe_jpeg_error *err = (pdfe_jpeg_error *)cinfo->err;
  pdfe_jpeg_report *report = err->report;
  if (level != -1) return; /* no trace needed */
  err->pub.num_warnings++;
  report->warning_count++;
  if (err->pub.msg_code >= 0 && err->pub.msg_code < 256)
    report->warning_codes[err->pub.msg_code / 64] |= (uint64_t)1 << (err->pub.msg_code % 64);
  if (report->warnings_stored < PDFE_WARNINGS) {
    (*err->pub.format_message)(cinfo, report->warnings[report->warnings_stored]);
    report->warnings_stored++;
  }
}

static void on_output_message(j_common_ptr cinfo) { (void)cinfo; }

/* Scan limit — as -maxscans of djpeg (cdjpeg.c, progress_monitor). */
static void on_progress(j_common_ptr cinfo) {
  pdfe_jpeg_progress *progress = (pdfe_jpeg_progress *)cinfo->progress;
  pdfe_jpeg_error *err = progress->err;
  int scan;
  if (!cinfo->is_decompressor) return;
  scan = ((j_decompress_ptr)cinfo)->input_scan_number;
  if (scan > 0 && (unsigned int)scan > progress->max_scans) {
    err->limit_hit = 1;
    err->report->msg_code = -1;
    snprintf(err->report->message, JMSG_LENGTH_MAX,
             "Scan number %d exceeds maximum scans (%u)", scan, progress->max_scans);
    longjmp(err->jump, 1);
  }
}

static void error_init(j_common_ptr cinfo_unused, pdfe_jpeg_error *err,
                       pdfe_jpeg_report *report) {
  (void)cinfo_unused;
  jpeg_std_error(&err->pub);
  err->pub.error_exit = on_error_exit;
  err->pub.emit_message = on_emit_message;
  err->pub.output_message = on_output_message;
  err->limit_hit = 0;
  err->report = report;
}

/* Result kind by the libjpeg error code. */
static int32_t classify(const pdfe_jpeg_error *err) {
  if (err->limit_hit) return PDFE_JPEG_LIMIT;
  switch (err->pub.msg_code) {
  case JERR_OUT_OF_MEMORY:
  case JERR_NO_BACKING_STORE:
    return PDFE_JPEG_LIMIT;
  case JERR_IMAGE_TOO_BIG:
  case JERR_BAD_PRECISION:
  case JERR_NOT_COMPILED: /* JERR_ARITH_NOTIMPL exists only when JPEG_LIB_VERSION < 70 */
  /* A colour conversion that libjpeg cannot do; in lossless — any except
     RGB → RGB (jdcolor.c:716). */
  case JERR_CONVERSION_NOTIMPL:
  case JERR_SOF_UNSUPPORTED: /* SOF of an unknown process (jdmarker.c:1033) */
    return PDFE_JPEG_UNSUPPORTED;
  default:
    return PDFE_JPEG_MALFORMED;
  }
}

static void report_reset(pdfe_jpeg_report *report) { memset(report, 0, sizeof *report); }

static void usage(pdfe_jpeg_report *report, const char *message) {
  report->kind = PDFE_JPEG_USAGE;
  report->msg_code = 0;
  snprintf(report->message, JMSG_LENGTH_MAX, "%s", message);
}

static int32_t color_code(J_COLOR_SPACE space) {
  switch (space) {
  case JCS_GRAYSCALE: return PDFE_COLOR_GRAY;
  case JCS_YCbCr: return PDFE_COLOR_YCBCR;
  case JCS_RGB: return PDFE_COLOR_RGB;
  case JCS_CMYK: return PDFE_COLOR_CMYK;
  case JCS_YCCK: return PDFE_COLOR_YCCK;
  default: return PDFE_COLOR_UNKNOWN;
  }
}

/* Output colour by the file colour — as default_decompress_parms (jdapimin.c):
   grey → grey, YCbCr and RGB → RGB, CMYK and YCCK → CMYK, anything else — without
   conversion. */
static J_COLOR_SPACE out_space(J_COLOR_SPACE space) {
  switch (space) {
  case JCS_GRAYSCALE: return JCS_GRAYSCALE;
  case JCS_YCbCr:
  case JCS_RGB: return JCS_RGB;
  case JCS_CMYK:
  case JCS_YCCK: return JCS_CMYK;
  default: return JCS_UNKNOWN;
  }
}

/* ---- decompression ----------------------------------------------------------- */

typedef struct {
  struct jpeg_decompress_struct cinfo;
  pdfe_jpeg_error err;
  pdfe_jpeg_progress progress;
  int alive;
  int started;
  pdfe_jpeg_count count; /* the session's memory (csrc/count.h), behind cinfo.client_data */
} pdfe_jpeg_decoder;

pdfe_jpeg_decoder *pdfe_jpeg_decoder_new(void) {
  pdfe_jpeg_decoder *d = (pdfe_jpeg_decoder *)calloc(1, sizeof *d);
  /* jpeg_create_decompress keeps client_data: the memory layer finds the count from the first
     block on. */
  if (d != NULL) d->cinfo.client_data = &d->count;
  return d;
}

/* The budget of the session's libjpeg memory before the header (0: none) and the limit it is. */
void pdfe_jpeg_decoder_budget(pdfe_jpeg_decoder *d, uint64_t budget, int32_t bound) {
  d->count.budget = budget;
  d->count.bound = bound;
}

/* The session's memory: the peak, which limit stopped it and the refused bytes. */
void pdfe_jpeg_decoder_count(const pdfe_jpeg_decoder *d, uint64_t *peak, int32_t *stop,
                             uint64_t *refused) {
  *peak = d->count.peak;
  *stop = d->count.stop;
  *refused = d->count.refused;
}

void pdfe_jpeg_decoder_free(pdfe_jpeg_decoder *d) {
  if (d == NULL) return;
  if (d->alive) jpeg_destroy_decompress(&d->cinfo);
  free(d);
}

static int32_t decoder_failed(pdfe_jpeg_decoder *d, pdfe_jpeg_report *report) {
  report->kind = classify(&d->err);
  jpeg_destroy_decompress(&d->cinfo);
  d->alive = 0;
  return report->kind;
}

/* Header, colour and output dimensions. color — PDFE_COLOR_*, −1 — the guess of
   libjpeg. An explicit colour is set after jpeg_read_header and before
   jpeg_calc_output_dimensions. */
int32_t pdfe_jpeg_decoder_header(pdfe_jpeg_decoder *d, const uint8_t *data,
                                 unsigned long len, long max_memory,
                                 unsigned int max_scans, int32_t color,
                                 pdfe_jpeg_header *header, pdfe_jpeg_report *report) {
  J_COLOR_SPACE space;
  int need;

  memset(header, 0, sizeof *header);
  if (d->alive) {
    usage(report, "decoder already used");
    return report->kind;
  }
  error_init(NULL, &d->err, report);
  d->cinfo.err = &d->err.pub;
  if (setjmp(d->err.jump)) {
    if (d->alive) return decoder_failed(d, report);
    report->kind = classify(&d->err);
    return report->kind;
  }
  jpeg_create_decompress(&d->cinfo);
  d->alive = 1;
  d->progress.pub.progress_monitor = on_progress;
  d->progress.err = &d->err;
  d->progress.max_scans = max_scans;
  d->cinfo.progress = &d->progress.pub;
  d->cinfo.mem->max_memory_to_use = max_memory;
  jpeg_mem_src(&d->cinfo, data, len);
  (void)jpeg_read_header(&d->cinfo, TRUE);

  header->width = d->cinfo.image_width;
  header->height = d->cinfo.image_height;
  header->components = d->cinfo.num_components;
  header->precision = d->cinfo.data_precision;
  header->color = color_code(d->cinfo.jpeg_color_space);
  header->jfif = d->cinfo.saw_JFIF_marker ? 1 : 0;
  header->adobe = d->cinfo.saw_Adobe_marker ? 1 : 0;
  header->adobe_transform = d->cinfo.Adobe_transform;
  header->progressive = d->cinfo.progressive_mode ? 1 : 0;
  header->arithmetic = d->cinfo.arith_code ? 1 : 0;
  header->lossless = d->cinfo.master->lossless ? 1 : 0;

  if (color >= 0) {
    switch (color) {
    case PDFE_COLOR_GRAY: space = JCS_GRAYSCALE; need = 1; break;
    case PDFE_COLOR_YCBCR: space = JCS_YCbCr; need = 3; break;
    case PDFE_COLOR_RGB: space = JCS_RGB; need = 3; break;
    case PDFE_COLOR_CMYK: space = JCS_CMYK; need = 4; break;
    case PDFE_COLOR_YCCK: space = JCS_YCCK; need = 4; break;
    default: space = JCS_UNKNOWN; need = 0; break;
    }
    if (need == 0 || need != d->cinfo.num_components) {
      jpeg_destroy_decompress(&d->cinfo);
      d->alive = 0;
      usage(report, "color does not match the number of components");
      return report->kind;
    }
    d->cinfo.jpeg_color_space = space;
  }
  d->cinfo.out_color_space = out_space(d->cinfo.jpeg_color_space);
  d->cinfo.dct_method = JDCT_ISLOW;
  d->cinfo.do_fancy_upsampling = TRUE;
  jpeg_calc_output_dimensions(&d->cinfo);

  header->out_width = d->cinfo.output_width;
  header->out_height = d->cinfo.output_height;
  header->out_components = d->cinfo.output_components;
  header->out_color = color_code(d->cinfo.out_color_space);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* jpeg_start_decompress: a multi-scan file is read whole into the buffer
   of coefficients under max_memory_to_use. */
int32_t pdfe_jpeg_decoder_start(pdfe_jpeg_decoder *d, pdfe_jpeg_report *report) {
  if (!d->alive || d->started) {
    usage(report, "decoder is not ready to start");
    return report->kind;
  }
  d->err.report = report;
  if (setjmp(d->err.jump)) return decoder_failed(d, report);
  (void)jpeg_start_decompress(&d->cinfo);
  d->started = 1;
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* Rows from top to bottom without padding into out (exactly len bytes), then
   jpeg_finish_decompress. A fault there, after the last row, does not take the rows back: it is
   handed on in the report; a limit still fails. */
int32_t pdfe_jpeg_decoder_read(pdfe_jpeg_decoder *d, uint8_t *out, size_t len,
                               pdfe_jpeg_report *report) {
  size_t stride;
  JSAMPROW row;

  if (!d->alive || !d->started) {
    usage(report, "decoder is not started");
    return report->kind;
  }
  stride = (size_t)d->cinfo.output_width * (size_t)d->cinfo.output_components;
  if (len != stride * (size_t)d->cinfo.output_height) {
    usage(report, "output buffer size does not match the image");
    return report->kind;
  }
  d->err.report = report;
  if (setjmp(d->err.jump)) return decoder_failed(d, report);
  while (d->cinfo.output_scanline < d->cinfo.output_height) {
    row = out + (size_t)d->cinfo.output_scanline * stride;
    (void)jpeg_read_scanlines(&d->cinfo, &row, 1);
  }
  if (setjmp(d->err.jump)) {
    if (decoder_failed(d, report) == PDFE_JPEG_LIMIT) return report->kind;
    report->finish_fault = 1;
    report->kind = PDFE_JPEG_OK;
    return PDFE_JPEG_OK;
  }
  (void)jpeg_finish_decompress(&d->cinfo);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* As pdfe_jpeg_decoder_read, but the first skip rows go to one scratch row and the rest into out
   (exactly len bytes): a band's lead-in step, decoded only so that the restart marker that ends it
   is processed as in the whole image. */
int32_t pdfe_jpeg_decoder_read_after(pdfe_jpeg_decoder *d, uint32_t skip, uint8_t *out,
                                     size_t len, pdfe_jpeg_report *report) {
  size_t stride;
  JSAMPROW row;
  JSAMPLE *scratch;

  if (!d->alive || !d->started) {
    usage(report, "decoder is not started");
    return report->kind;
  }
  stride = (size_t)d->cinfo.output_width * (size_t)d->cinfo.output_components;
  if (skip > d->cinfo.output_height ||
      len != stride * (size_t)(d->cinfo.output_height - skip)) {
    usage(report, "output buffer size does not match the image");
    return report->kind;
  }
  scratch = (JSAMPLE *)malloc(stride > 0 ? stride : 1);
  if (scratch == NULL) {
    report->kind = PDFE_JPEG_LIMIT;
    snprintf(report->message, JMSG_LENGTH_MAX, "out of memory");
    return report->kind;
  }
  d->err.report = report;
  if (setjmp(d->err.jump)) {
    free(scratch);
    return decoder_failed(d, report);
  }
  while (d->cinfo.output_scanline < d->cinfo.output_height) {
    if (d->cinfo.output_scanline < skip)
      row = scratch;
    else
      row = out + (size_t)(d->cinfo.output_scanline - skip) * stride;
    (void)jpeg_read_scanlines(&d->cinfo, &row, 1);
  }
  (void)jpeg_finish_decompress(&d->cinfo);
  free(scratch);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* ---- compression ------------------------------------------------------------- */

typedef struct {
  struct jpeg_compress_struct cinfo; /* first: grow_output finds everything through it */
  pdfe_jpeg_error err;
  unsigned char *buffer;
  unsigned long size;
  int dest_ready;   /* jpeg_mem_dest has run: term_destination may be called */
  size_t out_size;  /* size of the jpeg_mem_dest buffer */
  size_t out_cap;   /* limit of the buffer size */
  boolean (*grow)(j_compress_ptr); /* empty_output_buffer of jpeg_mem_dest */
} pdfe_jpeg_encoder;

/* Growth of the output buffer. jpeg_mem_dest doubles the buffer (jdatadst.c:142); if
   the doubled one exceeds out_cap — a 'limit' refusal before allocation. */
static boolean grow_output(j_compress_ptr cinfo) {
  pdfe_jpeg_encoder *e = (pdfe_jpeg_encoder *)cinfo;
  if (e->out_size > e->out_cap / 2) {
    e->err.limit_hit = 1;
    e->err.report->msg_code = -1;
    snprintf(e->err.report->message, JMSG_LENGTH_MAX,
             "JPEG output exceeds %lu bytes", (unsigned long)e->out_cap);
    longjmp(e->err.jump, 1);
  }
  if (!(*e->grow)(cinfo)) return FALSE;
  /* The buffer was full: the new free space is the size increase. */
  e->out_size += cinfo->dest->free_in_buffer;
  return TRUE;
}

/* Compression parameters — shared by pdfe_jpeg_encode and the streaming encoder: same settings —
   same bytes. */
static void encoder_params(j_compress_ptr cinfo, uint32_t width, uint32_t height,
                           J_COLOR_SPACE in_space, int components, int32_t quality, int h,
                           int v, int32_t ycc, uint32_t ppi) {
  int ci;
  cinfo->image_width = width;
  cinfo->image_height = height;
  cinfo->input_components = components;
  cinfo->in_color_space = in_space;
  jpeg_set_defaults(cinfo);
  if (ycc == 0 && in_space == JCS_RGB) jpeg_set_colorspace(cinfo, JCS_RGB);
  if (ycc == 1 && in_space == JCS_CMYK) jpeg_set_colorspace(cinfo, JCS_YCCK);
  if (ycc == 1 && in_space == JCS_RGB) jpeg_set_colorspace(cinfo, JCS_YCbCr);
  if (ycc == 0 && in_space == JCS_CMYK) jpeg_set_colorspace(cinfo, JCS_CMYK);
  jpeg_set_quality(cinfo, quality, TRUE);
  if (cinfo->jpeg_color_space == JCS_YCbCr || cinfo->jpeg_color_space == JCS_YCCK) {
    for (ci = 0; ci < cinfo->num_components; ci++) {
      int luma = ci == 0 || (ci == 3 && cinfo->jpeg_color_space == JCS_YCCK);
      cinfo->comp_info[ci].h_samp_factor = luma ? h : 1;
      cinfo->comp_info[ci].v_samp_factor = luma ? v : 1;
    }
  }
  if (ppi != 0) {
    cinfo->density_unit = 1;
    cinfo->X_density = (UINT16)ppi;
    cinfo->Y_density = (UINT16)ppi;
  }
}

/* An ICC profile in APP2 ICC_PROFILE markers (ICC.1:2022, Annex B.4): after jpeg_start_compress,
   before the first row — right after the JFIF/Adobe markers. icc_len 0 — no markers, the bytes are
   as before. Rust checks the length (at most 255 chunks). */
static void write_icc(j_compress_ptr cinfo, const uint8_t *icc, size_t icc_len) {
  if (icc != NULL && icc_len > 0)
    jpeg_write_icc_profile(cinfo, (const JOCTET *)icc, (unsigned int)icc_len);
}

/* pixels: 0 — grey, 1 — RGB, 2 — CMYK. subsampling: 0 — 4:4:4, 1 — 4:2:2,
   2 — 4:2:0. ycc: −1 — default, 0 — no YCC, 1 — YCbCr/YCCK. ppi: 0 —
   the default density (1:1 without units). For tests only (the facade API does not
   set them): progressive — jpeg_simple_progression, as cjpeg -progressive;
   lossless — jpeg_enable_lossless(1, 0), as cjpeg -lossless 1; out_cap —
   an output size limit below PDFE_JPEG_OUT_CAP (0 — PDFE_JPEG_OUT_CAP);
   restart_interval — cinfo->restart_interval in MCUs (0 — none, the default). The buffer *out
   is freed by pdfe_jpeg_buffer_free. Argument checks are in Rust. */
int32_t pdfe_jpeg_encode(const uint8_t *data, uint32_t width, uint32_t height,
                         int32_t pixels, int32_t quality, int32_t subsampling,
                         int32_t ycc, uint32_t ppi, int32_t progressive,
                         int32_t lossless, size_t out_cap, uint32_t restart_interval,
                         const uint8_t *icc, size_t icc_len, uint8_t **out, size_t *out_len,
                         pdfe_jpeg_report *report) {
  pdfe_jpeg_encoder *e;
  J_COLOR_SPACE in_space;
  int components, h, v;
  size_t stride;
  JSAMPROW row;
  int32_t kind;

  *out = NULL;
  *out_len = 0;
  report_reset(report);
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }

  e = (pdfe_jpeg_encoder *)calloc(1, sizeof *e);
  if (e == NULL) {
    report->kind = PDFE_JPEG_LIMIT;
    snprintf(report->message, JMSG_LENGTH_MAX, "out of memory");
    return report->kind;
  }
  e->out_cap = PDFE_JPEG_OUT_CAP;
  if (out_cap != 0 && out_cap < e->out_cap) e->out_cap = out_cap;
  error_init(NULL, &e->err, report);
  e->cinfo.err = &e->err.pub;
  if (setjmp(e->err.jump)) {
    kind = classify(&e->err);
    /* Growing the buffer frees the old one (empty_mem_output_buffer,
       jdatadst.c:150), and the address of the new one reaches e->buffer only through
       term_destination (term_mem_destination, jdatadst.c:195), which the error
       path does not call itself. Without this call the free below would free an already
       freed block (a malloc failure when growing to 16,384 bytes, 256×256 RGB q100
       noise — the process crashed with code 133). */
    if (e->dest_ready) (*e->cinfo.dest->term_destination)(&e->cinfo);
    jpeg_destroy_compress(&e->cinfo);
    free(e->buffer);
    free(e);
    report->kind = kind;
    return kind;
  }
  jpeg_create_compress(&e->cinfo);
  jpeg_mem_dest(&e->cinfo, &e->buffer, &e->size);
  e->dest_ready = 1;
  e->out_size = e->cinfo.dest->free_in_buffer; /* empty buffer: all of it is free */
  e->grow = e->cinfo.dest->empty_output_buffer;
  e->cinfo.dest->empty_output_buffer = grow_output;
  encoder_params(&e->cinfo, width, height, in_space, components, quality, h, v, ycc, ppi);
  if (progressive) jpeg_simple_progression(&e->cinfo);
  if (lossless) jpeg_enable_lossless(&e->cinfo, 1, 0);
  if (restart_interval) e->cinfo.restart_interval = (unsigned int)restart_interval;
  jpeg_start_compress(&e->cinfo, TRUE);
  write_icc(&e->cinfo, icc, icc_len);
  stride = (size_t)width * (size_t)components;
  while (e->cinfo.next_scanline < e->cinfo.image_height) {
    row = (JSAMPROW)(data + (size_t)e->cinfo.next_scanline * stride);
    (void)jpeg_write_scanlines(&e->cinfo, &row, 1);
  }
  jpeg_finish_compress(&e->cinfo);
  jpeg_destroy_compress(&e->cinfo);
  *out = e->buffer;
  *out_len = (size_t)e->size;
  free(e);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* ---- row-wise compression ------------------------------------ */

/* Byte sink: a 64 KiB chunk, a full chunk and the tail at finish — into the
   pending accumulator, which Rust takes after each call
   (pdfe_jpeg_stream_take, pdfe_jpeg_stream_clear). The stream bytes do not
   depend on the chunk size: libjpeg only writes into the sink. */
#define PDFE_JPEG_CHUNK 65536

typedef struct {
  struct jpeg_compress_struct cinfo; /* first: the callbacks find everything through it */
  pdfe_jpeg_error err;
  struct jpeg_destination_mgr dest;
  JOCTET chunk[PDFE_JPEG_CHUNK];
  unsigned char *pending;
  size_t len;
  size_t cap;
  int created; /* jpeg_create_compress has run */
  int dead;    /* there was an error: the libjpeg state is unusable */
} pdfe_jpeg_stream;

/* Append n bytes of the chunk to the accumulator; out of memory — a libjpeg error. */
static void stream_append(pdfe_jpeg_stream *s, size_t n) {
  if (n > s->cap - s->len) {
    size_t want = s->cap ? s->cap : PDFE_JPEG_CHUNK;
    unsigned char *grown;
    while (want - s->len < n) {
      if (want > SIZE_MAX / 2) ERREXIT(&s->cinfo, JERR_OUT_OF_MEMORY);
      want *= 2;
    }
    grown = (unsigned char *)realloc(s->pending, want);
    if (grown == NULL) ERREXIT(&s->cinfo, JERR_OUT_OF_MEMORY);
    s->pending = grown;
    s->cap = want;
  }
  memcpy(s->pending + s->len, s->chunk, n);
  s->len += n;
}

static void stream_init_destination(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
}

/* The chunk is full entirely (free_in_buffer is not looked at — libjpeg.txt says so). */
static boolean stream_empty_output_buffer(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  stream_append(s, PDFE_JPEG_CHUNK);
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
  return TRUE;
}

static void stream_term_destination(j_compress_ptr cinfo) {
  pdfe_jpeg_stream *s = (pdfe_jpeg_stream *)cinfo;
  stream_append(s, PDFE_JPEG_CHUNK - s->dest.free_in_buffer);
  s->dest.next_output_byte = s->chunk;
  s->dest.free_in_buffer = PDFE_JPEG_CHUNK;
}

pdfe_jpeg_stream *pdfe_jpeg_stream_new(void) {
  return (pdfe_jpeg_stream *)calloc(1, sizeof(pdfe_jpeg_stream));
}

void pdfe_jpeg_stream_free(pdfe_jpeg_stream *s) {
  if (s == NULL) return;
  if (s->created) jpeg_destroy_compress(&s->cinfo);
  free(s->pending);
  free(s);
}

/* A libjpeg error inside a call: the kind goes into report, the encoder is unusable from now on. */
static int32_t stream_failed(pdfe_jpeg_stream *s, pdfe_jpeg_report *report) {
  s->dead = 1;
  report->kind = classify(&s->err);
  return report->kind;
}

/* Start of compression: the same parameters as pdfe_jpeg_encode (without progressive and lossless),
   the start markers go into the accumulator. */
int32_t pdfe_jpeg_stream_start(pdfe_jpeg_stream *s, uint32_t width, uint32_t height,
                               int32_t pixels, int32_t quality, int32_t subsampling,
                               int32_t ycc, uint32_t ppi, const uint8_t *icc,
                               size_t icc_len, pdfe_jpeg_report *report) {
  J_COLOR_SPACE in_space;
  int components, h, v;

  report_reset(report);
  if (s->created || s->dead) {
    usage(report, "stream already started");
    return report->kind;
  }
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }
  error_init(NULL, &s->err, report);
  s->cinfo.err = &s->err.pub;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_create_compress(&s->cinfo);
  s->created = 1;
  s->dest.init_destination = stream_init_destination;
  s->dest.empty_output_buffer = stream_empty_output_buffer;
  s->dest.term_destination = stream_term_destination;
  s->cinfo.dest = &s->dest;
  encoder_params(&s->cinfo, width, height, in_space, components, quality, h, v, ycc, ppi);
  jpeg_start_compress(&s->cinfo, TRUE);
  write_icc(&s->cinfo, icc, icc_len);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* Start of compression with table scaling (as DCT of gs pdfwrite): Annex K tables × scale/100
   with force_baseline (jpeg_set_linear_quality, libjpeg.txt), h×v sampling for components 0 and
   3 and 1×1 for the others in any colour space, an Adobe marker without JFIF. The colour space
   by ycc — as in pdfe_jpeg_stream_start; no density (only JFIF writes it).
*/
int32_t pdfe_jpeg_stream_start_scaled(pdfe_jpeg_stream *s, uint32_t width, uint32_t height,
                                      int32_t pixels, int32_t scale, int32_t subsampling,
                                      int32_t ycc, pdfe_jpeg_report *report) {
  J_COLOR_SPACE in_space;
  int components, h, v, ci;

  report_reset(report);
  if (s->created || s->dead) {
    usage(report, "stream already started");
    return report->kind;
  }
  switch (pixels) {
  case 0: in_space = JCS_GRAYSCALE; components = 1; break;
  case 1: in_space = JCS_RGB; components = 3; break;
  case 2: in_space = JCS_CMYK; components = 4; break;
  default: usage(report, "unknown pixel layout"); return report->kind;
  }
  switch (subsampling) {
  case 0: h = 1; v = 1; break;
  case 1: h = 2; v = 1; break;
  case 2: h = 2; v = 2; break;
  default: usage(report, "unknown subsampling"); return report->kind;
  }
  error_init(NULL, &s->err, report);
  s->cinfo.err = &s->err.pub;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_create_compress(&s->cinfo);
  s->created = 1;
  s->dest.init_destination = stream_init_destination;
  s->dest.empty_output_buffer = stream_empty_output_buffer;
  s->dest.term_destination = stream_term_destination;
  s->cinfo.dest = &s->dest;
  encoder_params(&s->cinfo, width, height, in_space, components, 75, 1, 1, ycc, 0);
  jpeg_set_linear_quality(&s->cinfo, scale, TRUE);
  for (ci = 0; ci < s->cinfo.num_components; ci++) {
    int full = ci == 0 || ci == 3;
    s->cinfo.comp_info[ci].h_samp_factor = full ? h : 1;
    s->cinfo.comp_info[ci].v_samp_factor = full ? v : 1;
  }
  s->cinfo.write_JFIF_header = FALSE;
  s->cinfo.write_Adobe_marker = TRUE;
  jpeg_start_compress(&s->cinfo, TRUE);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* rows rows of width × components bytes each, one after another; no more rows than remain (checked in
   Rust). */
int32_t pdfe_jpeg_stream_write(pdfe_jpeg_stream *s, const uint8_t *data, uint32_t rows,
                               pdfe_jpeg_report *report) {
  size_t stride;
  uint32_t i;
  JSAMPROW row;

  report_reset(report);
  if (!s->created || s->dead) {
    usage(report, "stream is not started");
    return report->kind;
  }
  s->err.report = report;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  stride = (size_t)s->cinfo.image_width * (size_t)s->cinfo.input_components;
  for (i = 0; i < rows && s->cinfo.next_scanline < s->cinfo.image_height; i++) {
    row = (JSAMPROW)(data + (size_t)i * stride);
    (void)jpeg_write_scanlines(&s->cinfo, &row, 1);
  }
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

int32_t pdfe_jpeg_stream_finish(pdfe_jpeg_stream *s, pdfe_jpeg_report *report) {
  report_reset(report);
  if (!s->created || s->dead) {
    usage(report, "stream is not started");
    return report->kind;
  }
  s->err.report = report;
  if (setjmp(s->err.jump)) return stream_failed(s, report);
  jpeg_finish_compress(&s->cinfo);
  report->kind = PDFE_JPEG_OK;
  return PDFE_JPEG_OK;
}

/* The accumulated bytes: the pointer lives until the next encoder call. */
void pdfe_jpeg_stream_take(const pdfe_jpeg_stream *s, const uint8_t **out, size_t *len) {
  *out = s->pending;
  *len = s->len;
}

void pdfe_jpeg_stream_clear(pdfe_jpeg_stream *s) { s->len = 0; }

void pdfe_jpeg_buffer_free(uint8_t *buffer) { free(buffer); }

/* The code of the warning 'Premature end of JPEG file' of this libjpeg-turbo build. */
int32_t pdfe_jpeg_warning_eof(void) { return JWRN_JPEG_EOF; }
