#include "raspel.h"

#ifndef SLOTS
#ifdef FANOUT
#define SLOTS 128
#else
#define SLOTS 1
#endif
#endif

int32_t raspel_eval(const int64_t *in, uint64_t n, int64_t *out, uint64_t words) {
    if (!in || !out || n != 3 || words != 2 * SLOTS) return 2;
    const int64_t bid = in[0], reserve = in[1];
    if (bid < 0 || reserve < 0) return 2;
#ifdef ROUTED
    const int64_t pivot = in[2];
    const int clears = bid >= pivot ? (pivot >= reserve || bid >= reserve)
                                    : (pivot >= reserve && bid >= reserve);
#else
    const int clears = bid >= reserve;
#endif
    for (int i = 0; i < SLOTS; ++i) {
        out[2*i] = 1;
        out[2*i+1] = clears;
    }
    return 0;
}
