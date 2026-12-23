#include <sbc/sbc.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

struct msbc_ctx {
    sbc_t sbc;
};

void *msbc_new(void) {
    struct msbc_ctx *c = calloc(1, sizeof(*c));
    if (!c) return NULL;
    if (sbc_init_msbc(&c->sbc, 0) < 0) {
        free(c);
        return NULL;
    }
    c->sbc.endian = SBC_LE;
    return c;
}

void msbc_free(void *p) {
    struct msbc_ctx *c = p;
    if (!c) return;
    sbc_finish(&c->sbc);
    free(c);
}

long msbc_encode(void *p, const void *in, unsigned long inlen,
                 void *out, unsigned long outcap) {
    struct msbc_ctx *c = p;
    ssize_t written = 0;
    ssize_t r = sbc_encode(&c->sbc, in, inlen, out, outcap, &written);
    if (r < 0) return r;
    return (long)written;
}

long msbc_decode(void *p, const void *in, unsigned long inlen,
                 void *out, unsigned long outcap) {
    struct msbc_ctx *c = p;
    ssize_t written = 0;
    ssize_t r = sbc_decode(&c->sbc, in, inlen, out, outcap, &written);
    if (r < 0) return r;
    return (long)written;
}
