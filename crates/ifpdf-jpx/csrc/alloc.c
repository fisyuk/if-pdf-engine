/*
 * A counting OpenJPEG allocator in place of opj_malloc.c.
 *
 * The nine functions of opj_malloc.h. Every block is size + 48 bytes of the Rust
 * global allocator (ifpdf_jpx_raw_alloc in src/ffi.rs), so a counting global allocator
 * sees OpenJPEG's memory: before the user pointer lie the block's pointer and the
 * size. An ordinary block is aligned to 16, 'aligned' — to 16, 'aligned_32' — to 32;
 * the release is the same for all, so mixing opj_free and opj_aligned_free is safe.
 *
 *
 * The counter and the budget are thread-local: with MUTEX_stub OpenJPEG runs in
 * the calling thread. Exceeding the budget gives NULL (OpenJPEG reports an error) and
 * a flag for the facade: it tells 'no memory by budget' from other errors.
*/
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* As in opj_malloc.c: in this file the allocator itself needs malloc and free. */
#define OPJ_SKIP_POISON
#include "opj_malloc.h"

#if defined(_MSC_VER)
#define PDFE_TLS __declspec(thread)
#else
#define PDFE_TLS __thread
#endif

/* The Rust allocation pair: blocks aligned to 16, NULL — no memory. */
extern void *ifpdf_jpx_raw_alloc(size_t size, int zero);
extern void ifpdf_jpx_raw_free(void *raw, size_t size);

#define PDFE_HEADER 16u
#define PDFE_SLACK 48u

static PDFE_TLS uint64_t pdfe_used;
static PDFE_TLS uint64_t pdfe_peak;
static PDFE_TLS uint64_t pdfe_budget;
static PDFE_TLS int pdfe_over;

void pdfe_jpx_alloc_begin(uint64_t budget)
{
    pdfe_used = 0;
    pdfe_peak = 0;
    pdfe_budget = budget;
    pdfe_over = 0;
}

uint64_t pdfe_jpx_alloc_used(void)
{
    return pdfe_used;
}

uint64_t pdfe_jpx_alloc_peak(void)
{
    return pdfe_peak;
}

int pdfe_jpx_alloc_over(void)
{
    return pdfe_over;
}

static void *pdfe_alloc(size_t size, size_t align, int zero)
{
    uint64_t need;
    unsigned char *raw;
    uintptr_t user;
    if (size > SIZE_MAX - PDFE_SLACK) {
        pdfe_over = 1;
        return NULL;
    }
    need = (uint64_t)size;
    if (need > pdfe_budget || pdfe_used > pdfe_budget - need) {
        pdfe_over = 1;
        return NULL;
    }
    raw = (unsigned char *)ifpdf_jpx_raw_alloc(size + PDFE_SLACK, zero);
    if (raw == NULL) {
        return NULL;
    }
    user = ((uintptr_t)raw + PDFE_HEADER + (align - 1)) & ~(uintptr_t)(align - 1);
    ((void **)user)[-2] = raw;
    ((size_t *)user)[-1] = size;
    pdfe_used += need;
    if (pdfe_used > pdfe_peak) {
        pdfe_peak = pdfe_used;
    }
    return (void *)user;
}

static size_t pdfe_size(void *ptr)
{
    return ((size_t *)ptr)[-1];
}

static void pdfe_release(void *ptr)
{
    if (ptr == NULL) {
        return;
    }
    /* A block of another session of this thread: the counter does not go below zero. */
    pdfe_used -= pdfe_used < (uint64_t)pdfe_size(ptr) ? pdfe_used : (uint64_t)pdfe_size(ptr);
    ifpdf_jpx_raw_free(((void **)ptr)[-2], pdfe_size(ptr) + PDFE_SLACK);
}

static void *pdfe_realloc(void *ptr, size_t size, size_t align)
{
    void *next;
    size_t old;
    if (ptr == NULL) {
        return size == 0 ? NULL : pdfe_alloc(size, align, 0);
    }
    if (size == 0) {
        /* As in opj_malloc.c: the block is not released. */
        return NULL;
    }
    old = pdfe_size(ptr);
    next = pdfe_alloc(size, align, 0);
    if (next == NULL) {
        return NULL;
    }
    memcpy(next, ptr, old < size ? old : size);
    pdfe_release(ptr);
    return next;
}

void *opj_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 16, 0);
}

void *opj_calloc(size_t num, size_t size)
{
    if (num == 0 || size == 0) {
        return NULL;
    }
    if (num > SIZE_MAX / size) {
        pdfe_over = 1;
        return NULL;
    }
    return pdfe_alloc(num * size, 16, 1);
}

void *opj_aligned_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 16, 0);
}

void *opj_aligned_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 16);
}

void *opj_aligned_32_malloc(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    return pdfe_alloc(size, 32, 0);
}

void *opj_aligned_32_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 32);
}

void opj_aligned_free(void *ptr)
{
    pdfe_release(ptr);
}

void *opj_realloc(void *ptr, size_t size)
{
    return pdfe_realloc(ptr, size, 16);
}

void opj_free(void *ptr)
{
    pdfe_release(ptr);
}
