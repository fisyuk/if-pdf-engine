/*
 * The memory count of one libjpeg session: owned by the shim's decoder, reached by the memory
 * layer (csrc/jmemcount.c) through cinfo->client_data. A session without one (client_data NULL:
 * the compression sessions) is counted only by the Rust global allocator.
*/
#ifndef PDFE_JPEG_COUNT_H
#define PDFE_JPEG_COUNT_H

#include <stdint.h>

/* Which limit stopped the session; the same numbers in src/ffi.rs. */
#define PDFE_STOP_NONE 0
#define PDFE_STOP_ROOM 1
#define PDFE_STOP_CODEC 2

typedef struct {
  uint64_t used;    /* live bytes of the session's blocks */
  uint64_t peak;    /* the largest `used` */
  uint64_t budget;  /* 0: no budget beyond max_memory_to_use */
  int32_t bound;    /* the limit the budget is: PDFE_STOP_ROOM or PDFE_STOP_CODEC */
  int32_t short_of; /* the last jpeg_mem_available was cut by the budget */
  int32_t stop;     /* PDFE_STOP_*: the limit that refused a block or the backing store */
  uint64_t refused; /* the refused block's size, or the backing store's bytes */
} pdfe_jpeg_count;

#endif
