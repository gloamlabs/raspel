#include "raspel.h"

#ifndef STRIDE
#define STRIDE 1LL
#endif
#ifndef SLOTS
#define SLOTS 16
#endif

int32_t raspel_eval(const int64_t *in, uint64_t n, int64_t *out, uint64_t words) {
    if (!in || !out || n != 3 || words != 2 * SLOTS) return 2;
    const int64_t reading = in[0], ceiling = in[2];
    if (reading > ceiling) return 2;
#ifdef ROUTED
    const int64_t pivot = in[1];
    const int upper = reading >= pivot;
#endif
    for (int i = 0; i < SLOTS; ++i) {
#ifdef DESCENDING
        const int64_t cut = (SLOTS - i) * STRIDE;
#else
        const int64_t cut = (i + 1) * STRIDE;
#endif
#ifdef ROUTED
        const int above = upper ? (pivot >= cut || reading >= cut)
                                : (pivot >= cut && reading >= cut);
#else
        const int above = reading >= cut;
#endif
        out[2*i] = 1;
        out[2*i + 1] = above;
    }
    return 0;
}
