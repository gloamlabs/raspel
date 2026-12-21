#include "raspel.h"

#ifndef PERIOD
#define PERIOD 1
#endif
#ifndef STRIDE
#define STRIDE 1LL
#endif
#ifndef SLOTS
#define SLOTS 16
#endif

#ifdef TABLE
#include "cuts.h"
#endif

int32_t raspel_eval(const int64_t *in, uint64_t n, int64_t *out, uint64_t words) {
    if (!in || !out || n != 3 || words != 2 * SLOTS) return 2;
    const int64_t reading = in[0], ceiling = in[2];
    if (reading > ceiling) return 2;
#ifdef ROUTED
    const int64_t pivot = in[1];
    const int upper = reading >= pivot;
#endif
#ifdef GUARDED
    const int present = reading >= in[1];
#else
    const int present = 1;
#endif
    int base = 0;
#ifdef BLOCK
    // Only translated blocks require the period to divide the width.
    // Table entries are already in output order, including descending runs.
#ifdef LOOP_HINTS
#pragma clang loop unroll(disable) vectorize(disable) interleave(disable)
#endif
    for (; base + BLOCK <= SLOTS; base += BLOCK) {
#ifndef TABLE
        const int64_t shift = base * STRIDE;
#endif
#ifdef LOOP_HINTS
#pragma clang loop unroll(full)
#endif
        for (int k = 0; k < BLOCK; ++k) {
#ifdef TABLE
            const int64_t cut = (int64_t)CUTS[base+k];
#elif defined(DESCENDING)
            const int j = SLOTS - 1 - k;
            const int64_t cut = (j + 1) * STRIDE + j % PERIOD - shift;
#else
            const int64_t cut = (k + 1) * STRIDE + k % PERIOD + shift;
#endif
            out[2*(base+k)] = present;
            out[2*(base+k) + 1] = present & (reading >= cut);
        }
    }
#endif
    for (int i = base; i < SLOTS; ++i) {
#ifdef TABLE
        const int64_t cut = (int64_t)CUTS[i];
#else
#ifdef DESCENDING
        const int j = SLOTS - i - 1;
#else
        const int j = i;
#endif
        const int64_t cut = (j + 1) * STRIDE + j % PERIOD;
#endif
#ifdef ROUTED
        const int above = upper ? (pivot >= cut || reading >= cut)
                                : (pivot >= cut && reading >= cut);
#else
        const int above = reading >= cut;
#endif
        out[2*i] = present;
        out[2*i + 1] = present & above;
    }
    return 0;
}
