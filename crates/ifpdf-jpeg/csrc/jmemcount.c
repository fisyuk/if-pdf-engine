/*
 * The ifpdf-jpeg memory layer, built in place of the vendored jmemnobs.c: the system-dependent
 * memory interface of libjpeg (jmemsys.h) over the Rust global allocator (ifpdf_jpeg_alloc and
 * ifpdf_jpeg_free in src/ffi.rs), so a counting global allocator sees every libjpeg byte. A
 * session's count and budget live behind cinfo->client_data (pdfe_jpeg_count, set by the shim
 * before jpeg_create_decompress, which keeps client_data): per session, never per thread. With a
 * budget every block is checked before it is made, and jpeg_mem_available gives at most the
 * budget left, so the virtual arrays of a multi-scan frame stop at jpeg_open_backing_store; both
 * record which limit bound. Without a counter or a budget the behaviour is jmemnobs.c's:
 * max_memory_to_use alone bounds the virtual arrays.
 *
 * The Rust functions return normally before libjpeg raises any error: no longjmp crosses a Rust
 * frame.
*/
#define JPEG_INTERNALS
#include "jinclude.h"
#include "jpeglib.h"
#include "jmemsys.h"

#include "count.h"

extern void *ifpdf_jpeg_alloc(size_t size);
extern void ifpdf_jpeg_free(void *object, size_t size);

static pdfe_jpeg_count *count_of(j_common_ptr cinfo) {
  return (pdfe_jpeg_count *)cinfo->client_data;
}

static void *get(j_common_ptr cinfo, size_t size) {
  pdfe_jpeg_count *count = count_of(cinfo);
  void *object;

  if (count != NULL && count->budget != 0 &&
      ((uint64_t)size > count->budget || count->used > count->budget - (uint64_t)size)) {
    count->stop = count->bound;
    count->refused = (uint64_t)size;
    return NULL;
  }
  object = ifpdf_jpeg_alloc(size);
  if (object != NULL && count != NULL) {
    count->used += (uint64_t)size;
    if (count->used > count->peak) count->peak = count->used;
    /* A refusal libjpeg got past (the small pool asks again with less slop) is no stop: only a
       refusal that ends the decode names its limit. */
    count->stop = PDFE_STOP_NONE;
    count->refused = 0;
  }
  return object;
}

static void put(j_common_ptr cinfo, void *object, size_t size) {
  pdfe_jpeg_count *count = count_of(cinfo);

  if (object == NULL) return;
  ifpdf_jpeg_free(object, size);
  if (count != NULL)
    count->used -= count->used < (uint64_t)size ? count->used : (uint64_t)size;
}

GLOBAL(void *)
jpeg_get_small(j_common_ptr cinfo, size_t sizeofobject) {
  return get(cinfo, sizeofobject);
}

GLOBAL(void)
jpeg_free_small(j_common_ptr cinfo, void *object, size_t sizeofobject) {
  put(cinfo, object, sizeofobject);
}

GLOBAL(void *)
jpeg_get_large(j_common_ptr cinfo, size_t sizeofobject) {
  return get(cinfo, sizeofobject);
}

GLOBAL(void)
jpeg_free_large(j_common_ptr cinfo, void *object, size_t sizeofobject) {
  put(cinfo, object, sizeofobject);
}

/* jmemnobs.c's answer (max_memory_to_use less what the manager holds, or all it asks without
   one), cut to the budget left. */
GLOBAL(size_t)
jpeg_mem_available(j_common_ptr cinfo, size_t min_bytes_needed, size_t max_bytes_needed,
                   size_t already_allocated) {
  pdfe_jpeg_count *count = count_of(cinfo);
  size_t avail;

  (void)min_bytes_needed;
  if (cinfo->mem->max_memory_to_use) {
    if ((size_t)cinfo->mem->max_memory_to_use > already_allocated)
      avail = cinfo->mem->max_memory_to_use - already_allocated;
    else
      avail = 0;
  } else {
    avail = max_bytes_needed;
  }
  if (count != NULL && count->budget != 0) {
    uint64_t left = count->used < count->budget ? count->budget - count->used : 0;
    count->short_of = (uint64_t)avail > left;
    if (count->short_of) avail = (size_t)left;
  }
  return avail;
}

/* No backing store: the stop is recorded with the limit that cut jpeg_mem_available. */
GLOBAL(void)
jpeg_open_backing_store(j_common_ptr cinfo, backing_store_ptr info, long total_bytes_needed) {
  pdfe_jpeg_count *count = count_of(cinfo);

  (void)info;
  if (count != NULL) {
    count->stop = count->short_of ? count->bound : PDFE_STOP_CODEC;
    count->refused = total_bytes_needed > 0 ? (uint64_t)total_bytes_needed : 0;
  }
  ERREXIT(cinfo, JERR_NO_BACKING_STORE);
}

GLOBAL(long)
jpeg_mem_init(j_common_ptr cinfo) {
  (void)cinfo;
  return 0; /* max_memory_to_use 0, as jmemnobs.c; the shim sets it after the create call */
}

GLOBAL(void)
jpeg_mem_term(j_common_ptr cinfo) {
  (void)cinfo;
}
