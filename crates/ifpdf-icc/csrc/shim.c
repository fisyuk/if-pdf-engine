/*
 * Shim of ifpdf-icc over LittleCMS 2.19.1 — the only thing that Rust
 * calls. There is no global mutable state.
 *
 * Context scheme (R1): every transform has its own lcms2 context with a memory
 * plug-in and an error handler. Both profiles are opened in it, the transform
 * is built, the profiles are closed. The stages of the pipeline keep the
 * context of the profile they were copied from (cmsStageDup), so the profiles
 * and the transform live in one context. The profile header is read in a
 * temporary context that is deleted at once.
 *
 * The memory plug-in holds a budget: before a block comes a 16-byte header
 * with the size and the owner, the sum of live bytes and one allocation are
 * not above the budget, the counters are atomic. The plug-in also replaces the
 * built-in lcms2 limit of 512 MB per allocation (cmserr.c). A request of zero
 * size is NULL without a flag, as in lcms2.
 *
 * Reserve: a request over the budget raises the limit flag, and the result of
 * the call is the refusal 'limit'. But a small request (up to PDFE_ICC_SMALL
 * bytes) still gets memory from the reserve — not more than PDFE_ICC_RESERVE
 * bytes over the budget per context. lcms2 2.19.1 does not check some small
 * allocations for NULL: the profile mutex (defMtxCreate, cmserr.c:592;
 * defMtxDestroy, cmserr.c:600) and the copy of a stage matrix (MatrixElemDup,
 * cmslut.c:352); NULL there is a process crash (SIGSEGV at budgets of 3 979
 * and 38 362 bytes). A large request over the budget and a request over the
 * reserve are NULL.
*/

#include <limits.h>
#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "lcms2_plugin.h"

/* Results of the calls; the same numbers are in src/ffi.rs. */
#define PDFE_ICC_OK 0
#define PDFE_ICC_LIMIT 1
#define PDFE_ICC_LCMS 2
#define PDFE_ICC_USAGE 3

#define PDFE_ICC_TEXT 256
#define PDFE_ICC_BUILTIN_NONE 0
#define PDFE_ICC_BUILTIN_LAB_D50 1

/* ---- atomic operations: built-in compiler functions -------------------- */

#if defined(__GNUC__) || defined(__clang__)

static size_t atomic_load_size(volatile size_t *p) {
  return __atomic_load_n(p, __ATOMIC_SEQ_CST);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return __atomic_compare_exchange_n(p, &expected, desired, 0, __ATOMIC_SEQ_CST,
                                     __ATOMIC_SEQ_CST);
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)__atomic_fetch_sub(p, v, __ATOMIC_SEQ_CST);
}
static void atomic_set_flag(volatile long *p) {
  __atomic_store_n(p, 1L, __ATOMIC_SEQ_CST);
}
static long atomic_load_flag(volatile long *p) {
  return __atomic_load_n(p, __ATOMIC_SEQ_CST);
}
static int atomic_claim_flag(volatile long *p) {
  long expected = 0;
  return __atomic_compare_exchange_n(p, &expected, 1L, 0, __ATOMIC_SEQ_CST,
                                     __ATOMIC_SEQ_CST);
}

#elif defined(_MSC_VER)

#include <intrin.h>

#if defined(_WIN64)
static size_t atomic_load_size(volatile size_t *p) {
  return (size_t)_InterlockedCompareExchange64((volatile __int64 *)p, 0, 0);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return (size_t)_InterlockedCompareExchange64((volatile __int64 *)p,
                                               (__int64)desired,
                                               (__int64)expected) == expected;
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)_InterlockedExchangeAdd64((volatile __int64 *)p, -(__int64)v);
}
#else
static size_t atomic_load_size(volatile size_t *p) {
  return (size_t)_InterlockedCompareExchange((volatile long *)p, 0, 0);
}
static int atomic_cas_size(volatile size_t *p, size_t expected, size_t desired) {
  return (size_t)_InterlockedCompareExchange((volatile long *)p, (long)desired,
                                             (long)expected) == expected;
}
static void atomic_sub_size(volatile size_t *p, size_t v) {
  (void)_InterlockedExchangeAdd((volatile long *)p, -(long)v);
}
#endif
static void atomic_set_flag(volatile long *p) { (void)_InterlockedExchange(p, 1); }
static long atomic_load_flag(volatile long *p) {
  return _InterlockedCompareExchange(p, 0, 0);
}
static int atomic_claim_flag(volatile long *p) {
  return _InterlockedCompareExchange(p, 1, 0) == 0;
}

#else
#error "ifpdf-icc: GCC, Clang or MSVC atomic builtins are required"
#endif

/* ---- context state ------------------------------------------------------ */

typedef struct {
  size_t budget;
  volatile size_t live;
  volatile long limit;
  volatile long error_claimed;
  cmsUInt32Number error_code;
  char error_text[PDFE_ICC_TEXT];
} pdfe_icc_state;

typedef struct {
  uint32_t code;
  char text[PDFE_ICC_TEXT];
} pdfe_icc_error;

typedef struct {
  uint32_t color_space;
  uint32_t pcs;
  uint32_t device_class;
  int32_t channels;
} pdfe_icc_info;

typedef struct {
  const uint8_t *bytes;
  size_t len;
  int builtin;
  int model;
} pdfe_icc_side;

typedef struct {
  pdfe_icc_state state;
  cmsContext context;
  cmsHTRANSFORM transform;
  cmsUInt32Number flags; /* the flags the transform was built with */
  int not_lcms; /* the "differs from lcms" mark (link_of_mode, transform_build) */
} pdfe_icc_transform;

static void state_init(pdfe_icc_state *st, size_t budget) {
  memset(st, 0, sizeof *st);
  st->budget = budget;
}

static void error_copy(const pdfe_icc_state *st, pdfe_icc_error *err) {
  memset(err, 0, sizeof *err);
  if (st->error_claimed) {
    err->code = st->error_code;
    memcpy(err->text, st->error_text, PDFE_ICC_TEXT);
    err->text[PDFE_ICC_TEXT - 1] = '\0';
  }
}

/* ---- memory plug-in ----------------------------------------------------- */

#define HEADER 16

typedef struct {
  size_t size;
  pdfe_icc_state *owner;
} block_header;

typedef char header_fits_in_16_bytes[(sizeof(block_header) <= HEADER) ? 1 : -1];

#define PDFE_ICC_SMALL 4096u            /* a small request — from the reserve */
#define PDFE_ICC_RESERVE ((size_t)1 << 20) /* reserve over the budget */

/* Accounting of a block in st. Over the budget — the limit flag; a small request still
   gets room in the reserve (see the start of the file). */
static int reserve(pdfe_icc_state *st, size_t size) {
  size_t ceiling = st->budget > SIZE_MAX - PDFE_ICC_RESERVE
                       ? SIZE_MAX
                       : st->budget + PDFE_ICC_RESERVE;
  for (;;) {
    size_t live = atomic_load_size(&st->live);
    if (size > st->budget || live > st->budget - size) {
      atomic_set_flag(&st->limit);
      /* size <= PDFE_ICC_SMALL < ceiling: subtraction without overflow. */
      if (size > PDFE_ICC_SMALL || live > ceiling - size) return 0;
    }
    if (atomic_cas_size(&st->live, live, live + size)) return 1;
  }
}

/* Allocation with accounting in st; st == NULL — without accounting (context not found). */
static void *state_alloc(pdfe_icc_state *st, size_t size) {
  unsigned char *raw;
  block_header header;

  if (size == 0) return NULL;
  if (size > SIZE_MAX - HEADER) {
    if (st != NULL) atomic_set_flag(&st->limit);
    return NULL;
  }
  if (st != NULL && !reserve(st, size)) return NULL;
  raw = (unsigned char *)malloc(HEADER + size);
  if (raw == NULL) {
    if (st != NULL) {
      atomic_sub_size(&st->live, size);
      atomic_set_flag(&st->limit);
    }
    return NULL;
  }
  header.size = size;
  header.owner = st;
  memcpy(raw, &header, sizeof header);
  return raw + HEADER;
}

static block_header block_of(void *ptr) {
  block_header header;
  memcpy(&header, (unsigned char *)ptr - HEADER, sizeof header);
  return header;
}

static void *mem_malloc(cmsContext ctx, cmsUInt32Number size) {
  return state_alloc((pdfe_icc_state *)cmsGetContextUserData(ctx), size);
}

static void *mem_malloc_zero(cmsContext ctx, cmsUInt32Number size) {
  void *p = mem_malloc(ctx, size);
  if (p != NULL) memset(p, 0, size);
  return p;
}

static void mem_free(cmsContext ctx, void *ptr) {
  block_header header;
  (void)ctx;
  if (ptr == NULL) return;
  header = block_of(ptr);
  if (header.owner != NULL) atomic_sub_size(&header.owner->live, header.size);
  free((unsigned char *)ptr - HEADER);
}

static void *mem_realloc(cmsContext ctx, void *ptr, cmsUInt32Number size) {
  block_header header;
  void *fresh;

  if (ptr == NULL) return mem_malloc(ctx, size);
  if (size == 0) return NULL;
  header = block_of(ptr);
  fresh = state_alloc(header.owner, size);
  if (fresh == NULL) return NULL;
  memcpy(fresh, ptr, header.size < size ? header.size : size);
  mem_free(ctx, ptr);
  return fresh;
}

static void *mem_calloc(cmsContext ctx, cmsUInt32Number num, cmsUInt32Number size) {
  pdfe_icc_state *st = (pdfe_icc_state *)cmsGetContextUserData(ctx);
  size_t total;
  void *p;

  if (num == 0 || size == 0) return NULL;
  if ((size_t)num > SIZE_MAX / size) {
    if (st != NULL) atomic_set_flag(&st->limit);
    return NULL;
  }
  total = (size_t)num * size;
  p = state_alloc(st, total);
  if (p != NULL) memset(p, 0, total);
  return p;
}

static void *mem_dup(cmsContext ctx, const void *org, cmsUInt32Number size) {
  void *p = mem_malloc(ctx, size);
  if (p != NULL && org != NULL) memmove(p, org, size);
  return p;
}

static cmsPluginMemHandler mem_plugin = {
  { cmsPluginMagicNumber, LCMS_VERSION, cmsPluginMemHandlerSig, NULL },
  mem_malloc, mem_free, mem_realloc, mem_malloc_zero, mem_calloc, mem_dup
};

/* ---- errors ------------------------------------------------------------- */

static void log_error(cmsContext ctx, cmsUInt32Number code, const char *text) {
  pdfe_icc_state *st = (pdfe_icc_state *)cmsGetContextUserData(ctx);
  size_t n;

  if (st == NULL || !atomic_claim_flag(&st->error_claimed)) return;
  st->error_code = code;
  if (text == NULL) text = "";
  n = strlen(text);
  if (n > PDFE_ICC_TEXT - 1) n = PDFE_ICC_TEXT - 1;
  memcpy(st->error_text, text, n);
  st->error_text[n] = '\0';
}

static cmsContext context_new(pdfe_icc_state *st) {
  cmsContext ctx = cmsCreateContext(&mem_plugin, st);
  if (ctx != NULL) cmsSetLogErrorHandlerTHR(ctx, log_error);
  return ctx;
}

/* Result by state: the limit flag outweighs the object and the error code. */
static int failure(pdfe_icc_state *st, pdfe_icc_error *err) {
  error_copy(st, err);
  return atomic_load_flag(&st->limit) ? PDFE_ICC_LIMIT : PDFE_ICC_LCMS;
}

static cmsHPROFILE open_profile(cmsContext ctx, const uint8_t *bytes, size_t len,
                                int builtin) {
  if (builtin == PDFE_ICC_BUILTIN_LAB_D50) return cmsCreateLab4ProfileTHR(ctx, NULL);
  if (builtin != PDFE_ICC_BUILTIN_NONE || bytes == NULL || len > 0xFFFFFFFFu)
    return NULL;
  return cmsOpenProfileFromMemTHR(ctx, bytes, (cmsUInt32Number)len);
}

/* Models of the facade → lcms2 formats, always 16 bit. */
static cmsUInt32Number model_format(int model) {
  switch (model) {
  case 0: return TYPE_GRAY_16;
  case 1: return TYPE_RGB_16;
  case 2: return TYPE_CMYK_16;
  case 3: return TYPE_Lab_16;
  /* Five to seven inks in the order of the profile's channels: the code is their
     number. */
  case 5: return TYPE_CMYK5_16;
  case 6: return TYPE_CMYK6_16;
  case 7: return TYPE_CMYK7_16;
  default: return 0;
  }
}

/* ---- black point compensation modes --------------------
 *
 * `bpc` of pdfe_icc_transform_new and pdfe_icc_transform_chain: 0 none, 1 the
 * lcms flag, 2 ISO 18619 (per pair: chains of three and more profiles take the
 * lcms flag, transform_build).
 *
 * Bypass. At Perceptual and Saturation lcms 2.19.1 turns BPC on for a step
 * whose destination profile is version 4 or later, whatever the caller asks
 * (`_cmsLinkProfiles`, src/cmscnvrt.c). The engine's links without BPC go
 * through an own rendering intent handler (the public plugin API,
 * `cmsPluginRenderingIntent`) with codes PDFE_ICC_BYPASS + intent: it calls
 * `_cmsDefaultICCintents` with the real intents and BPC off at every step.
 * The forcing looks at codes 0 and 2 only, so an own code passes it by.
 *
 * Mode 0 at Perceptual, source version < 4, destination version >= 4 on
 * tables (BToD0 or BToA0) and not Lab: the ICC.1:2022 §6.3.4.3 correction,
 * a chain [source, abstract XYZ profile, destination] with a constant
 * matrix (a_k = 1 - Xb_k / Xi_k, offset Xb_k; Tables 14 and 16). The other
 * way, source version >= 4 with a perceptual transform (DToB0 or AToB0) and
 * not Lab, destination version < 4 and not Lab: the inverse matrix (1 / a_k,
 * offset -Xb_k / a_k), so the black of the version 4 connection space is the
 * black 0 of the older one. Device links and named colour profiles have
 * neither: their tables do not meet in the connection space.
 *
 * Mode 2 at Relative: the lcms flag. At Perceptual and Saturation: source
 * and destination black points by ISO 18619 (§4.2.3 SBP, §4.2.4 and the
 * draft §4.2.5 DBP), the matrix of §4.2.6 (the per-channel lcms form gives
 * the same numbers for neutral points); equal within 1e-6 per element to the
 * matrix lcms would apply (its own black points and formula) -> the link
 * with the lcms flag; else the own matrix in the chain above (identity: the
 * bypass link) and the "differs from lcms" mark. Data spaces other than
 * Gray, RGB, CMYK, Lab, device link and named colour classes and a
 * destination without a PCS -> data transform are outside ISO 18619 §4.1:
 * the lcms flag. Black preserving intents (10-15) keep the lcms flag
 * semantics. */

#define PDFE_ICC_BPC_NONE 0
#define PDFE_ICC_BPC_LCMS 1
#define PDFE_ICC_BPC_ISO 2
#define PDFE_ICC_BYPASS 0x10000u
#define PDFE_ICC_MAX_PROFILES 255u
#define PDFE_ICC_RAMP 256

static const double d50[3] = {0.9642, 1.0, 0.8249};
#define MAX_ENCODEABLE (1.0 + 32767.0 / 32768.0)

static cmsPipeline *bypass_link(cmsContext ctx, cmsUInt32Number n,
                                cmsUInt32Number intents[], cmsHPROFILE profiles[],
                                cmsBool bpc[], cmsFloat64Number adaptation[],
                                cmsUInt32Number flags) {
  cmsUInt32Number real[PDFE_ICC_MAX_PROFILES];
  cmsBool off[PDFE_ICC_MAX_PROFILES];
  cmsUInt32Number i;

  (void)bpc;
  if (n == 0 || n > PDFE_ICC_MAX_PROFILES) return NULL;
  for (i = 0; i < n; i++) {
    real[i] = intents[i] >= PDFE_ICC_BYPASS ? intents[i] - PDFE_ICC_BYPASS : intents[i];
    off[i] = FALSE;
  }
  return _cmsDefaultICCintents(ctx, n, real, profiles, off, adaptation, flags);
}

#define BYPASS_PLUGIN(intent, next)                                             \
  {{cmsPluginMagicNumber, LCMS_VERSION, cmsPluginRenderingIntentSig, (next)}, \
   PDFE_ICC_BYPASS + (intent), bypass_link,                                    \
   "ifpdf-icc: ICC intent without forced black point compensation"}

static cmsPluginRenderingIntent bypass_s = BYPASS_PLUGIN(INTENT_SATURATION, NULL);
static cmsPluginRenderingIntent bypass_r =
    BYPASS_PLUGIN(INTENT_RELATIVE_COLORIMETRIC, (cmsPluginBase *)&bypass_s);
static cmsPluginRenderingIntent bypass_p =
    BYPASS_PLUGIN(INTENT_PERCEPTUAL, (cmsPluginBase *)&bypass_r);

static int is_v4(cmsHPROFILE h) { return cmsGetEncodedICCversion(h) >= 0x4000000u; }

static int is_lab(cmsHPROFILE h) { return cmsGetColorSpace(h) == cmsSigLabData; }

/* "On tables" for an intent (interpretation 15; ICC.1:2022 §8.10.2 (a)-(c)). */
static int on_tables(cmsHPROFILE h, int intent) {
  static const cmsTagSignature b2d[3] = {cmsSigBToD0Tag, cmsSigBToD1Tag, cmsSigBToD2Tag};
  static const cmsTagSignature b2a[3] = {cmsSigBToA0Tag, cmsSigBToA1Tag, cmsSigBToA2Tag};
  if (intent < 0 || intent > 2) return 0;
  return cmsIsTag(h, b2d[intent]) || cmsIsTag(h, b2a[intent]) || cmsIsTag(h, cmsSigBToA0Tag);
}

static int any_btoa(cmsHPROFILE h) {
  return cmsIsTag(h, cmsSigBToA0Tag) || cmsIsTag(h, cmsSigBToA1Tag) ||
         cmsIsTag(h, cmsSigBToA2Tag) || cmsIsTag(h, cmsSigBToD0Tag) ||
         cmsIsTag(h, cmsSigBToD1Tag) || cmsIsTag(h, cmsSigBToD2Tag);
}

/* Double format and scale (CMYK 0-100) of a profile's data space; 0 outside
   Gray, RGB, CMYK, Lab. */
static cmsUInt32Number dbl_format(cmsHPROFILE h, double *scale) {
  *scale = 1.0;
  switch (cmsGetColorSpace(h)) {
  case cmsSigGrayData: return TYPE_GRAY_DBL;
  case cmsSigRgbData: return TYPE_RGB_DBL;
  case cmsSigCmykData: *scale = 100.0; return TYPE_CMYK_DBL;
  case cmsSigLabData: return TYPE_Lab_DBL;
  default: return 0;
  }
}

/* T of ISO 18619 on `n` values: a link without BPC through the bypass code,
   double, NOOPTIMIZE|NOCACHE. Device values in [0, 1]. */
static int t_apply(cmsContext ctx, cmsHPROFILE from, cmsHPROFILE to, int intent,
                   const double *in, double *out, cmsUInt32Number n) {
  double sf, sd;
  cmsUInt32Number ff = dbl_format(from, &sf), fd = dbl_format(to, &sd), i;
  cmsUInt32Number ci = cmsChannelsOfColorSpace(cmsGetColorSpace(from));
  cmsUInt32Number co = cmsChannelsOfColorSpace(cmsGetColorSpace(to));
  double buf[PDFE_ICC_RAMP * 4];
  cmsHTRANSFORM xf;

  if (ff == 0 || fd == 0 || n > PDFE_ICC_RAMP || ci > 4 || co > 4) return 0;
  for (i = 0; i < n * ci; i++) buf[i] = in[i] * sf;
  xf = cmsCreateTransformTHR(ctx, from, ff, to, fd, PDFE_ICC_BYPASS + (cmsUInt32Number)intent,
                             cmsFLAGS_NOOPTIMIZE | cmsFLAGS_NOCACHE);
  if (xf == NULL) return 0;
  cmsDoTransform(xf, buf, out, n);
  cmsDeleteTransform(xf);
  for (i = 0; i < n * co; i++) out[i] /= sd;
  return 1;
}

static double clamp_l(double l) { return l < 0.0 ? 0.0 : (l > 50.0 ? 50.0 : l); }

/* D() of ISO 18619 §4.2.2.2: L* of the darkest vertex; -1 on failure. */
static double darkest_l(cmsContext ctx, cmsHPROFILE h, cmsHPROFILE lab, int intent) {
  static const double gray[2][4] = {{0}, {1}};
  static const double rgb[2][4] = {{0, 0, 0}, {1, 1, 1}};
  static const double cmyk[4][4] = {{0, 0, 0, 0}, {1, 1, 1, 1}, {0, 0, 0, 1}, {1, 1, 1, 0}};
  const double(*v)[4];
  double in[16], out[12], best = 1e9;
  int n, k, c, ch;

  switch (cmsGetColorSpace(h)) {
  case cmsSigGrayData: v = gray; n = 2; ch = 1; break;
  case cmsSigRgbData: v = rgb; n = 2; ch = 3; break;
  case cmsSigCmykData: v = cmyk; n = 4; ch = 4; break;
  default: return -1.0;
  }
  for (k = 0; k < n; k++)
    for (c = 0; c < ch; c++) in[k * ch + c] = v[k][c];
  if (!t_apply(ctx, h, lab, intent, in, out, (cmsUInt32Number)n)) return -1.0;
  for (k = 0; k < n; k++)
    if (out[k * 3] < best) best = out[k * 3];
  return clamp_l(best);
}

/* SBP L* of ISO 18619 §4.2.3; -1 on failure. */
static double sbp_l(cmsContext ctx, cmsHPROFILE h, cmsHPROFILE lab, int intent) {
  double zero[3] = {0, 0, 0}, local[4], out[3];
  if (is_lab(h)) return 0.0;
  if (cmsGetColorSpace(h) == cmsSigCmykData && any_btoa(h)) {
    if (!t_apply(ctx, lab, h, INTENT_PERCEPTUAL, zero, local, 1)) return -1.0;
    if (!t_apply(ctx, h, lab, intent, local, out, 1)) return -1.0;
    return clamp_l(out[0]);
  }
  return darkest_l(ctx, h, lab, intent);
}

static double det3(double m[3][3]) {
  return m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
         m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
         m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
}

/* Draft ISO/CD 18619 §4.2.5.5: least squares quadric over the shadow points
   0.03 <= y < 0.25 of the normalized ramp and its root. */
static double fit_root(const double *in, const double *out, int n) {
  double s[5] = {0}, t[3] = {0}, m[3][3], q[3][3], sol[3], dt, a, b, c, dd;
  double mn = out[0], mx = out[n - 1];
  int i, k, r, used = 0;

  for (i = 0; i < n; i++) {
    double y = (out[i] - mn) / (mx - mn), xp = 1.0;
    if (!(y >= 0.03 && y < 0.25)) continue;
    used++;
    for (k = 0; k < 5; k++) {
      s[k] += xp;
      if (k < 3) t[k] += y * xp;
      xp *= in[i];
    }
  }
  if (used < 3) return 0.0;
  for (r = 0; r < 3; r++)
    for (k = 0; k < 3; k++) m[r][k] = s[r + k];
  dt = det3(m);
  if (dt == 0.0) return 0.0;
  for (k = 0; k < 3; k++) {
    memcpy(q, m, sizeof q);
    for (r = 0; r < 3; r++) q[r][k] = t[r];
    sol[k] = det3(q) / dt;
  }
  c = sol[0];
  b = sol[1];
  a = sol[2];
  if (fabs(a) < 1e-10) return b == 0.0 ? 0.0 : clamp_l(-c / b);
  dd = b * b - 4 * a * c;
  return dd <= 0 ? 0.0 : clamp_l((-b + sqrt(dd)) / (2 * a));
}

/* DBP L* of ISO 18619 §4.2.4 (not on tables) and draft §4.2.5 (on tables,
   InitialLab = 0 at Perceptual and Saturation); Lab -> 0 (interpretation 15);
   -1 on failure. */
static double dbp_l(cmsContext ctx, cmsHPROFILE h, cmsHPROFILE lab, int intent) {
  double inr[PDFE_ICC_RAMP], ramp[PDFE_ICC_RAMP * 3], dev[PDFE_ICC_RAMP * 4];
  double back[PDFE_ICC_RAMP * 3], out[PDFE_ICC_RAMP];
  int i;

  if (is_lab(h)) return 0.0;
  if (!on_tables(h, intent)) return darkest_l(ctx, h, lab, intent);
  for (i = 0; i < PDFE_ICC_RAMP; i++) {
    inr[i] = 100.0 * i / (PDFE_ICC_RAMP - 1);
    ramp[i * 3] = inr[i];
    ramp[i * 3 + 1] = 0.0;
    ramp[i * 3 + 2] = 0.0;
  }
  if (!t_apply(ctx, lab, h, intent, ramp, dev, PDFE_ICC_RAMP) ||
      !t_apply(ctx, h, lab, INTENT_RELATIVE_COLORIMETRIC, dev, back, PDFE_ICC_RAMP))
    return -1.0;
  for (i = 0; i < PDFE_ICC_RAMP; i++) out[i] = back[i * 3];
  for (i = PDFE_ICC_RAMP - 2; i >= 0; i--)
    if (out[i + 1] < out[i]) out[i] = out[i + 1];
  if (!(out[0] < out[PDFE_ICC_RAMP - 1])) return 0.0;
  return fit_root(inr, out, PDFE_ICC_RAMP);
}

/* Y of L* (draft §4.2.6), L* < 0 -> 0. */
static double y_of_l(double l) {
  if (l < 0.0) l = 0.0;
  return l > 8.0 ? pow((l + 16.0) / 116.0, 3.0) : l * pow(24.0 / 116.0, 3.0) / 8.0;
}

typedef struct {
  double m[9];
  double off[3];
} bpc_matrix;

static void matrix_identity(bpc_matrix *x) {
  memset(x, 0, sizeof *x);
  x->m[0] = x->m[4] = x->m[8] = 1.0;
}

/* The per-channel BPC matrix; the offset in the lcms XYZ encoding. */
static void matrix_of_points(const double s[3], const double d[3], bpc_matrix *x) {
  int k;
  memset(x, 0, sizeof *x);
  for (k = 0; k < 3; k++) {
    double t = s[k] - d50[k];
    x->m[4 * k] = (d[k] - d50[k]) / t;
    x->off[k] = -d50[k] * (d[k] - s[k]) / t / MAX_ENCODEABLE;
  }
}

/* The matrix lcms applies with its flag: its black points, identity when
   they are equal or the deviation is below 0.002. */
static void lcms_matrix(cmsHPROFILE src, cmsHPROFILE dst, int intent, bpc_matrix *x) {
  cmsCIEXYZ sb, db;
  double s[3], d[3], dev = 0.0;
  int k;

  matrix_identity(x);
  if (!cmsDetectBlackPoint(&sb, src, (cmsUInt32Number)intent, 0)) memset(&sb, 0, sizeof sb);
  if (!cmsDetectDestinationBlackPoint(&db, dst, (cmsUInt32Number)intent, 0))
    memset(&db, 0, sizeof db);
  s[0] = sb.X; s[1] = sb.Y; s[2] = sb.Z;
  d[0] = db.X; d[1] = db.Y; d[2] = db.Z;
  if (s[0] == d[0] && s[1] == d[1] && s[2] == d[2]) return;
  matrix_of_points(s, d, x);
  for (k = 0; k < 9; k++) dev += fabs(x->m[k] - ((k % 4 == 0) ? 1.0 : 0.0));
  for (k = 0; k < 3; k++) dev += fabs(x->off[k]);
  if (dev < 0.002) matrix_identity(x);
}

static void iso_matrix(double ls, double ld, bpc_matrix *x) {
  double s[3], d[3];
  int k;
  if (ls == ld) {
    matrix_identity(x);
    return;
  }
  for (k = 0; k < 3; k++) {
    s[k] = y_of_l(ls) * d50[k];
    d[k] = y_of_l(ld) * d50[k];
  }
  matrix_of_points(s, d, x);
}

static int matrix_close(const bpc_matrix *a, const bpc_matrix *b) {
  int k;
  for (k = 0; k < 9; k++)
    if (fabs(a->m[k] - b->m[k]) > 1e-6) return 0;
  for (k = 0; k < 3; k++)
    if (fabs(a->off[k] - b->off[k]) > 1e-6) return 0;
  return 1;
}

static int matrix_is_identity(const bpc_matrix *x) {
  bpc_matrix id;
  matrix_identity(&id);
  return memcmp(x, &id, sizeof id) == 0;
}

/* Whether the tables of a profile of this class meet in the connection space. */
static int by_pcs(cmsHPROFILE h) {
  cmsProfileClassSignature c = cmsGetDeviceClass(h);
  return c != cmsSigLinkClass && c != cmsSigNamedColorClass;
}

/* The ICC.1:2022 §6.3.4.3 matrix between the black 0 of the perceptual transforms before
 * version 4 and the black of version 4 (Tables 14 and 16) into `x`; 0: the pair has none. */
static int perceptual_black(cmsHPROFILE in, cmsHPROFILE outp, bpc_matrix *x) {
  static const double black[3] = {0.003357, 0.003479, 0.002869};
  int to_v4 = !is_v4(in) && is_v4(outp) && on_tables(outp, INTENT_PERCEPTUAL);
  int from_v4 = is_v4(in) && !is_v4(outp) && !is_lab(in) &&
                (cmsIsTag(in, cmsSigDToB0Tag) || cmsIsTag(in, cmsSigAToB0Tag));
  int k;

  if ((!to_v4 && !from_v4) || is_lab(outp) || !by_pcs(in) || !by_pcs(outp)) return 0;
  matrix_identity(x);
  for (k = 0; k < 3; k++) {
    double a = 1.0 - black[k] / d50[k];
    x->m[4 * k] = to_v4 ? a : 1.0 / a;
    x->off[k] = (to_v4 ? black[k] : -black[k] / a) / MAX_ENCODEABLE;
  }
  return 1;
}

/* An abstract XYZ -> XYZ profile of one matrix stage (version 4.4). */
static cmsHPROFILE abstract_xyz(cmsContext ctx, const bpc_matrix *x) {
  cmsHPROFILE h = cmsCreateProfilePlaceholder(ctx);
  cmsPipeline *lut;
  cmsStage *stage;
  int ok;

  if (h == NULL) return NULL;
  cmsSetProfileVersion(h, 4.4);
  cmsSetDeviceClass(h, cmsSigAbstractClass);
  cmsSetColorSpace(h, cmsSigXYZData);
  cmsSetPCS(h, cmsSigXYZData);
  lut = cmsPipelineAlloc(ctx, 3, 3);
  stage = lut != NULL ? cmsStageAllocMatrix(ctx, 3, 3, x->m, x->off) : NULL;
  ok = stage != NULL && cmsPipelineInsertStage(lut, cmsAT_END, stage);
  if (!ok && stage != NULL) cmsStageFree(stage);
  ok = ok && cmsWriteTag(h, cmsSigAToB0Tag, lut);
  if (lut != NULL) cmsPipelineFree(lut);
  if (!ok) {
    cmsCloseProfile(h);
    return NULL;
  }
  return h;
}

static cmsHTRANSFORM chain(cmsContext ctx, cmsHPROFILE in, cmsUInt32Number in_format,
                           cmsHPROFILE outp, cmsUInt32Number out_format, int intent,
                           cmsUInt32Number flags, const bpc_matrix *x) {
  cmsHPROFILE hs[3];
  cmsHTRANSFORM xf;
  hs[0] = in;
  hs[1] = abstract_xyz(ctx, x);
  hs[2] = outp;
  if (hs[1] == NULL) return NULL;
  xf = cmsCreateMultiprofileTransformTHR(ctx, hs, 3, in_format, out_format,
                                         PDFE_ICC_BYPASS + (cmsUInt32Number)intent, flags);
  cmsCloseProfile(hs[1]);
  return xf;
}

static int iso_scope(cmsHPROFILE src, cmsHPROFILE dst, int intent) {
  double scale;
  cmsProfileClassSignature cs = cmsGetDeviceClass(src), cd = cmsGetDeviceClass(dst);
  if (dbl_format(src, &scale) == 0 || dbl_format(dst, &scale) == 0) return 0;
  if (cs == cmsSigLinkClass || cs == cmsSigNamedColorClass || cd == cmsSigLinkClass ||
      cd == cmsSigNamedColorClass)
    return 0;
  return is_lab(dst) || on_tables(dst, intent) || cmsIsMatrixShaper(dst);
}

/* The ISO 18619 matrix of the pair at Perceptual or Saturation into `im` (T through the
 * bypass code, registered by the caller); 1 when it differs from the lcms matrix within
 * 1e-6. Pairs outside the ISO 18619 scope and failed black points: 0. */
static int iso_differs(pdfe_icc_transform *t, cmsHPROFILE in, cmsHPROFILE outp, int intent,
                       bpc_matrix *im) {
  cmsContext ctx = t->context;
  cmsHPROFILE lab;
  double ls = -1.0, ld = -1.0;
  bpc_matrix lm;
  if (!iso_scope(in, outp, intent)) return 0;
  lab = cmsCreateLab2ProfileTHR(ctx, NULL);
  if (lab != NULL) {
    ls = sbp_l(ctx, in, lab, intent);
    if (ls >= 0.0) ld = dbp_l(ctx, outp, lab, intent);
    cmsCloseProfile(lab);
  }
  if (ls < 0.0 || ld < 0.0) return 0;
  lcms_matrix(in, outp, intent, &lm);
  iso_matrix(ls, ld, im);
  return !matrix_close(&lm, im);
}

/* The link of `bpc` at intent 0-3; `not_lcms` gets the mark: the ISO 18619 matrix of the
 * pair differs from the lcms one at Perceptual or Saturation, in mode 2 and in mode 1 (the
 * gs rule of kind C12 counts by the standard rule). */
static cmsHTRANSFORM link_of_mode(pdfe_icc_transform *t, cmsHPROFILE in,
                                  cmsUInt32Number in_format, cmsHPROFILE outp,
                                  cmsUInt32Number out_format, int intent, int bpc,
                                  cmsUInt32Number flags, int *not_lcms) {
  cmsContext ctx = t->context;
  cmsUInt32Number code = (cmsUInt32Number)intent;
  int ps = intent == INTENT_PERCEPTUAL || intent == INTENT_SATURATION;
  bpc_matrix im;

  *not_lcms = 0;
  if (!ps)
    return cmsCreateTransformTHR(ctx, in, in_format, outp, out_format, code,
                                 bpc == PDFE_ICC_BPC_NONE
                                     ? flags
                                     : flags | cmsFLAGS_BLACKPOINTCOMPENSATION);
  if (!cmsPluginTHR(ctx, &bypass_p)) return NULL;
  code = PDFE_ICC_BYPASS + (cmsUInt32Number)intent;
  if (bpc == PDFE_ICC_BPC_NONE) {
    bpc_matrix fix;
    if (intent == INTENT_PERCEPTUAL && perceptual_black(in, outp, &fix))
      return chain(ctx, in, in_format, outp, out_format, intent, flags, &fix);
    return cmsCreateTransformTHR(ctx, in, in_format, outp, out_format, code, flags);
  }
  *not_lcms = iso_differs(t, in, outp, intent, &im);
  if (atomic_load_flag(&t->state.limit)) return NULL;
  if (*not_lcms && bpc == PDFE_ICC_BPC_ISO) {
    if (matrix_is_identity(&im))
      return cmsCreateTransformTHR(ctx, in, in_format, outp, out_format, code, flags);
    return chain(ctx, in, in_format, outp, out_format, intent, flags, &im);
  }
  return cmsCreateTransformTHR(ctx, in, in_format, outp, out_format, (cmsUInt32Number)intent,
                               flags | cmsFLAGS_BLACKPOINTCOMPENSATION);
}

/* ---- calls from Rust ---------------------------------------------------- */

int pdfe_icc_lcms_version(void) { return LCMS_VERSION; }

int pdfe_icc_profile_info(const uint8_t *bytes, size_t len, int builtin,
                          size_t budget, pdfe_icc_info *info, pdfe_icc_error *err) {
  pdfe_icc_state st;
  cmsContext ctx;
  cmsHPROFILE profile;
  int opened = 0;

  memset(info, 0, sizeof *info);
  state_init(&st, budget);
  ctx = context_new(&st);
  if (ctx == NULL) return failure(&st, err);
  profile = open_profile(ctx, bytes, len, builtin);
  if (profile != NULL) {
    opened = 1;
    info->color_space = (uint32_t)cmsGetColorSpace(profile);
    info->pcs = (uint32_t)cmsGetPCS(profile);
    info->device_class = (uint32_t)cmsGetDeviceClass(profile);
    info->channels = (int32_t)cmsChannelsOfColorSpace(cmsGetColorSpace(profile));
    cmsCloseProfile(profile);
  }
  cmsDeleteContext(ctx);
  if (atomic_load_flag(&st.limit) || !opened) return failure(&st, err);
  error_copy(&st, err);
  return PDFE_ICC_OK;
}

/* Whether the profile has the "from CIE" side: *has is 1 when Lab D50 -> profile
   builds at relative colorimetric, with the bypass intent and NOOPTIMIZE as in
   t_apply. A tag that is there but does not read gives 0. The code and text of the
   lcms2 refusal are not an error of the call. */
int pdfe_icc_profile_from_lab(const uint8_t *bytes, size_t len, int builtin,
                              size_t budget, int *has, pdfe_icc_error *err) {
  pdfe_icc_state st;
  cmsContext ctx;
  cmsHPROFILE profile, lab;
  cmsHTRANSFORM xf;
  double scale;
  cmsUInt32Number format;
  int opened = 0;

  *has = 0;
  state_init(&st, budget);
  ctx = context_new(&st);
  if (ctx == NULL) return failure(&st, err);
  profile = open_profile(ctx, bytes, len, builtin);
  lab = cmsCreateLab4ProfileTHR(ctx, NULL);
  if (profile != NULL && lab != NULL) {
    opened = 1;
    format = dbl_format(profile, &scale);
    if (format != 0 && cmsPluginTHR(ctx, &bypass_p)) {
      xf = cmsCreateTransformTHR(ctx, lab, TYPE_Lab_DBL, profile, format,
                                 PDFE_ICC_BYPASS + INTENT_RELATIVE_COLORIMETRIC,
                                 cmsFLAGS_NOOPTIMIZE | cmsFLAGS_NOCACHE);
      if (xf != NULL) {
        *has = 1;
        cmsDeleteTransform(xf);
      }
    }
  }
  if (lab != NULL) cmsCloseProfile(lab);
  if (profile != NULL) cmsCloseProfile(profile);
  cmsDeleteContext(ctx);
  if (atomic_load_flag(&st.limit) || !opened) return failure(&st, err);
  memset(err, 0, sizeof *err);
  return PDFE_ICC_OK;
}

/* The names of the tag `clrt` in its order: *count of them, each in PDFE_ICC_NAME bytes
   of `names` with a zero at the end (ICC.1:2022 10.5: 32 bytes with one), at most
   cmsMAXCHANNELS, the most lcms2 reads. No tag, or one that does not read, gives 0; the
   refusal of lcms2 is then not an error of the call. */
#define PDFE_ICC_NAME 33
int pdfe_icc_profile_colorants(const uint8_t *bytes, size_t len, int builtin,
                               size_t budget, char *names, int *count,
                               pdfe_icc_error *err) {
  pdfe_icc_state st;
  cmsContext ctx;
  cmsHPROFILE profile;
  const cmsNAMEDCOLORLIST *list;
  char name[cmsMAX_PATH];
  cmsUInt32Number i, n;
  int opened = 0;

  *count = 0;
  state_init(&st, budget);
  ctx = context_new(&st);
  if (ctx == NULL) return failure(&st, err);
  profile = open_profile(ctx, bytes, len, builtin);
  if (profile != NULL) {
    opened = 1;
    /* The list belongs to the profile. */
    list = (const cmsNAMEDCOLORLIST *)cmsReadTag(profile, cmsSigColorantTableTag);
    n = list == NULL ? 0 : cmsNamedColorCount(list);
    for (i = 0; i < n && i < cmsMAXCHANNELS; i++) {
      memset(name, 0, sizeof name);
      if (!cmsNamedColorInfo(list, i, name, NULL, NULL, NULL, NULL)) break;
      memcpy(names + i * PDFE_ICC_NAME, name, PDFE_ICC_NAME - 1);
      names[i * PDFE_ICC_NAME + PDFE_ICC_NAME - 1] = 0;
      *count = (int)i + 1;
    }
    cmsCloseProfile(profile);
  }
  cmsDeleteContext(ctx);
  if (atomic_load_flag(&st.limit) || !opened) return failure(&st, err);
  memset(err, 0, sizeof *err);
  return PDFE_ICC_OK;
}

/* Precalculation code of the facade (`Precalc` in src/lib.rs) -> lcms2 flags:
   0 - default grid, 1 - cmsFLAGS_HIGHRESPRECALC, 2 - cmsFLAGS_NOOPTIMIZE (the
   pipeline of the profiles is applied as it is, no precalculated table). */
static int precalc_flags(int precalc, cmsUInt32Number *flags) {
  switch (precalc) {
  case 0: return 1;
  case 1: *flags |= cmsFLAGS_HIGHRESPRECALC; return 1;
  case 2: *flags |= cmsFLAGS_NOOPTIMIZE; return 1;
  default: return 0;
  }
}

/* The longest chain of pdfe_icc_transform_chain. */
#define PDFE_ICC_CHAIN_MAX 8

/* One builder for both calls; `bpc` is the mode code above. Two profiles at
   intents 0-3 (either call): link_of_mode. Otherwise multi == 0: two profiles,
   cmsCreateTransformTHR; multi != 0: count profiles in a row,
   cmsCreateMultiprofileTransformTHR, one intent and one set of flags (the lcms
   flag when `bpc` is not 0) for every entry. */
static int transform_build(const pdfe_icc_side *sides, int count, int multi,
                           int in_model, int out_model, int intent, int precalc,
                           int bpc, size_t budget, pdfe_icc_transform **out,
                           pdfe_icc_error *err) {
  pdfe_icc_transform *t;
  cmsHPROFILE profiles[PDFE_ICC_CHAIN_MAX];
  cmsHTRANSFORM xf = NULL;
  cmsUInt32Number in_format = model_format(in_model);
  cmsUInt32Number out_format = model_format(out_model);
  cmsUInt32Number flags = 0;
  int opened = 0;
  int status;
  int i;

  *out = NULL;
  memset(err, 0, sizeof *err);
  /* Intents 0–3 and 10–15 (with black preservation: K only 10–12, K plane
     13–15; include/lcms2.h of the embedded lcms2). The rest — an invalid call. */
  if (in_format == 0 || out_format == 0 || budget == 0 || sides == NULL ||
      count < 1 || count > PDFE_ICC_CHAIN_MAX || (!multi && count != 2) ||
      !((intent >= 0 && intent <= 3) || (intent >= 10 && intent <= 15)) ||
      bpc < PDFE_ICC_BPC_NONE || bpc > PDFE_ICC_BPC_ISO || !precalc_flags(precalc, &flags))
    return PDFE_ICC_USAGE;

  t = (pdfe_icc_transform *)malloc(sizeof *t);
  if (t == NULL) return PDFE_ICC_LIMIT;
  state_init(&t->state, budget);
  t->flags = bpc == PDFE_ICC_BPC_NONE ? flags : flags | cmsFLAGS_BLACKPOINTCOMPENSATION;
  t->not_lcms = 0;
  t->context = context_new(&t->state);
  if (t->context == NULL) {
    status = failure(&t->state, err);
    free(t);
    return status;
  }
  for (i = 0; i < count; i++) {
    profiles[i] = open_profile(t->context, sides[i].bytes, sides[i].len,
                               sides[i].builtin);
    if (profiles[i] == NULL) break;
    opened++;
  }
  if (opened == count) {
    if (count == 2 && intent < 10)
      /* One pair, two-profile call or chain: the link of the mode `bpc`. */
      xf = link_of_mode(t, profiles[0], in_format, profiles[1], out_format, intent, bpc,
                        flags, &t->not_lcms);
    else if (!multi)
      xf = cmsCreateTransformTHR(t->context, profiles[0], in_format, profiles[1],
                                 out_format, (cmsUInt32Number)intent, t->flags);
    else {
      /* One profile, a black preserving intent, or three and more profiles: the
         lcms flag at every step when `bpc` is not 0. The mode is defined per
         source/destination pair; for three and more profiles the shim builds no
         per-pair mode, and at Perceptual and Saturation with compensation on such
         a chain carries the "differs from lcms" mark (kind C12).
*/
      xf = cmsCreateMultiprofileTransformTHR(t->context, profiles, (cmsUInt32Number)count,
                                             in_format, out_format,
                                             (cmsUInt32Number)intent, t->flags);
      if (count > 2 && bpc != PDFE_ICC_BPC_NONE &&
          (intent == INTENT_PERCEPTUAL || intent == INTENT_SATURATION))
        t->not_lcms = 1;
    }
  }
  for (i = 0; i < opened; i++) cmsCloseProfile(profiles[i]);

  /* The limit flag was raised at least once — a refusal, even if lcms2 built
     the transform: on a memory refusal it silently changes the pipeline (Z9). */
  if (atomic_load_flag(&t->state.limit) || xf == NULL) {
    if (xf != NULL) cmsDeleteTransform(xf);
    status = failure(&t->state, err);
    cmsDeleteContext(t->context);
    free(t);
    return status;
  }
  t->transform = xf;
  *out = t;
  return PDFE_ICC_OK;
}

/* precalc: the code of precalc_flags (0 and 1 are the former `high` flag). */
int pdfe_icc_transform_new(const pdfe_icc_side *src, const pdfe_icc_side *dst,
                           int intent, int precalc, int bpc, size_t budget,
                           pdfe_icc_transform **out, pdfe_icc_error *err) {
  pdfe_icc_side sides[2];

  *out = NULL;
  memset(err, 0, sizeof *err);
  if (src == NULL || dst == NULL) return PDFE_ICC_USAGE;
  sides[0] = *src;
  sides[1] = *dst;
  return transform_build(sides, 2, 0, src->model, dst->model, intent, precalc, bpc,
                         budget, out, err);
}

/* The multi-profile transform over `count` profiles in a row (1 to
   PDFE_ICC_CHAIN_MAX): the data go in by the format of in_model and come out by
   the format of out_model; the `model` fields of the sides are not read. A
   profile in the middle of a conversion is listed twice: lcms2 takes it as a
   destination, then as a source. */
int pdfe_icc_transform_chain(const pdfe_icc_side *sides, int count, int in_model,
                             int out_model, int intent, int precalc, int bpc,
                             size_t budget, pdfe_icc_transform **out,
                             pdfe_icc_error *err) {
  return transform_build(sides, count, 1, in_model, out_model, intent, precalc, bpc,
                         budget, out, err);
}

/* The transform as a device-link profile of version 3.4 with the flags the
   transform was built with (cmsTransform2DeviceLink), serialized to bytes
   (cmsSaveProfileToMem). The link is built in the context of the transform, so
   its memory goes to the same budget; the bytes are a plain malloc block the
   caller frees with pdfe_icc_bytes_free. */
int pdfe_icc_transform_freeze(pdfe_icc_transform *t, uint8_t **bytes, size_t *len,
                              pdfe_icc_error *err) {
  cmsHPROFILE link;
  cmsUInt32Number size = 0;
  uint8_t *buffer = NULL;

  *bytes = NULL;
  *len = 0;
  memset(err, 0, sizeof *err);
  link = cmsTransform2DeviceLink(t->transform, 3.4, t->flags);
  if (link != NULL) {
    if (cmsSaveProfileToMem(link, NULL, &size) && size > 0) {
      buffer = (uint8_t *)malloc(size);
      if (buffer == NULL) {
        atomic_set_flag(&t->state.limit);
      } else if (!cmsSaveProfileToMem(link, buffer, &size)) {
        free(buffer);
        buffer = NULL;
      }
    }
    cmsCloseProfile(link);
  }
  if (atomic_load_flag(&t->state.limit) || buffer == NULL) {
    free(buffer);
    return failure(&t->state, err);
  }
  *bytes = buffer;
  *len = size;
  return PDFE_ICC_OK;
}

void pdfe_icc_bytes_free(uint8_t *bytes) { free(bytes); }

void pdfe_icc_transform_apply(pdfe_icc_transform *t, const uint16_t *input,
                              uint16_t *output, uint32_t pixels) {
  cmsDoTransform(t->transform, input, output, pixels);
}

int pdfe_icc_transform_not_lcms(const pdfe_icc_transform *t) { return t->not_lcms; }

size_t pdfe_icc_transform_memory(pdfe_icc_transform *t) {
  return atomic_load_size(&t->state.live);
}

void pdfe_icc_transform_free(pdfe_icc_transform *t) {
  if (t == NULL) return;
  cmsDeleteTransform(t->transform);
  cmsDeleteContext(t->context);
  free(t);
}
