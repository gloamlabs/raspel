#define _POSIX_C_SOURCE 200809L
#include "raspel.h"
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#ifndef PASSES
#define PASSES 512
#endif
#ifndef PERIOD
#define PERIOD 1
#endif
#ifndef STRIDE
#define STRIDE 1LL
#endif
#ifndef SLOTS
#if defined(FANOUT)
#define SLOTS 128
#elif defined(BANDS)
#define SLOTS 16
#elif defined(TEMPERATURE)
#define SLOTS 2
#else
#define SLOTS 1
#endif
#endif
enum { ROWS = 8192, WORDS = 2 * SLOTS };
static int64_t rows[ROWS][3];

static uint64_t clock_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) exit(2);
    return (uint64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static int rejects(const int64_t *in, uint64_t n, uint64_t length) {
    int64_t buffer[WORDS + 2];
    for (int j = 0; j < WORDS + 2; ++j) buffer[j] = 71;
    if (raspel_eval(in, n, buffer + 1, length) != 2) return 0;
    for (int j = 0; j < WORDS + 2; ++j)
        if (buffer[j] != 71) return 0;
    return 1;
}

static int correct(const int64_t *in) {
    int64_t buffer[WORDS + 2];
    int64_t *out = buffer + 1;
    for (int j = 0; j < WORDS + 2; ++j) buffer[j] = -1;
#ifdef GUARDED
    const int present = in[0] >= in[1];
#else
    const int present = 1;
#endif
    if (raspel_eval(in, 3, out, WORDS) != 0 || out[0] != present) return 0;
    if (buffer[0] != -1 || buffer[WORDS + 1] != -1) return 0;
#if defined(BANDS)
    // Each cut lies in its own stride interval. The quotient counts
    // all earlier cuts plus the current one if its offset was reached.
    int64_t passed = in[0] / STRIDE;
    if (passed > 0 && in[0] % STRIDE < (passed - 1) % PERIOD) --passed;
    for (int i = 0; i < SLOTS; ++i) {
#ifdef DESCENDING
        const int index = SLOTS - 1 - i;
#else
        const int index = i;
#endif
        if (out[2*index] != present || out[2*index + 1] != (present && passed > i)) return 0;
    }
    return 1;
#elif defined(TEMPERATURE)
    const int active = in[0] >= in[1];
    return out[1] == active && out[2] == active && out[3] == (active && in[0] > in[2]);
#else
    for (int i = 0; i < WORDS; i += 2)
        if (out[i] != 1 || out[i+1] != (in[0] >= in[1])) return 0;
    return 1;
#endif
}

int main(void) {
    int64_t out[WORDS] = {0};
    uint64_t seed = 227;
    for (int i = 0; i < ROWS; ++i) {
        for (int j = 0; j < 3; ++j) {
            seed = seed * UINT64_C(6364136223846793005) + 1;
            rows[i][j] = (int64_t)(seed >> 1);
        }
    }
#if defined(BANDS)
    // Exercise every band and both routing directions, including signed edges.
    for (int i = 0; i < ROWS; ++i) {
#if STRIDE == 1
        rows[i][0] = rows[i][0] % (SLOTS + 8) - 4;
        rows[i][1] = rows[i][1] % (SLOTS + 8) - 4;
#else
        // Include each threshold and its predecessor. The benchmark
        // validates the last cut including its offset before codegen.
        const int64_t band = i >= 2 && i < 2 + 2 * SLOTS
            ? i / 2 : rows[i][0] % (SLOTS + 1);
        const int64_t offset = band ? (band - 1) % PERIOD : 0;
        rows[i][0] = band * STRIDE + offset - (i % 2);
        rows[i][1] = (rows[i][1] % (SLOTS + 1)) * STRIDE;
#endif
#ifdef GUARDED
        // Test both sides of every cut while present, then exercise
        // absent true comparisons to catch any unmasked payloads.
        if (i >= 2 && i < 2 + 3 * SLOTS) {
            const int j = (i - 2) / 3;
            const int phase = (i - 2) % 3;
            const int64_t cut = (j + 1) * STRIDE + j % PERIOD;
            rows[i][0] = cut - (phase == 0);
            rows[i][1] = phase == 2 ? INT64_MAX : rows[i][0];
        }
#endif
        const int64_t pad = rows[i][2] % 8;
        rows[i][2] = rows[i][0] > INT64_MAX - pad ? INT64_MAX : rows[i][0] + pad;
    }
    rows[0][0] = INT64_MIN;
    rows[0][1] = rows[0][2] = INT64_MAX;
    rows[1][0] = rows[1][2] = INT64_MAX;
    rows[1][1] = INT64_MIN;
    const int64_t bad[3] = {1, 0, 0};
#elif defined(TEMPERATURE)
    for (int i = 0; i < ROWS; ++i) {
        if (rows[i][1] > rows[i][2]) {
            int64_t t = rows[i][1];
            rows[i][1] = rows[i][2];
            rows[i][2] = t;
        }
    }
    rows[0][0] = rows[0][1] = INT64_MIN;
    rows[0][2] = INT64_MAX;
    rows[1][0] = rows[1][1] = rows[1][2] = INT64_MAX;
    const int64_t bad[3] = {1, 5, 3};
#else
    rows[0][0] = rows[0][1] = INT64_MAX;
    rows[0][2] = INT64_MIN;
    rows[1][0] = rows[1][1] = 0;
    rows[1][2] = INT64_MAX;
    const int64_t bad[3] = {-1, 0, 1};
#endif
    if (!rejects(bad, 3, WORDS) || !rejects(NULL, 3, WORDS) || !rejects(rows[0], 2, WORDS)
        || !rejects(rows[0], 3, WORDS - 1) || !rejects(rows[0], 3, WORDS + 1)
        || !rejects(rows[0], 3, 1) || raspel_eval(rows[0], 3, NULL, WORDS) != 2) return 3;
    // Check every row independently before timing. No LTO or inlining
    // across the object boundary, so every timed call has observable effects.
    for (int i = 0; i < ROWS; ++i) {
        if (!correct(rows[i])) return 4;
    }
#ifdef GUARD_PERCENT
    // The original edge cases above must pass even for a 0% or 100% run.
    // Shuffle a fixed number of labels with a seed independent of the inputs.
    const int target = (ROWS * GUARD_PERCENT + 50) / 100;
    unsigned char active[ROWS];
    for (int i = 0; i < ROWS; ++i) active[i] = i < target;
    uint64_t state = 1138;
    for (int i = ROWS - 1; i > 0; --i) {
        state = state * UINT64_C(6364136223846793005) + 1;
        const int j = (state >> 32) % (i + 1);
        const unsigned char tmp = active[i];
        active[i] = active[j];
        active[j] = tmp;
    }
    for (int i = 0; i < ROWS; ++i) {
        // INT64_MAX cannot be below any legal pivot. Use the same
        // readings across controlled runs, including the 100% case.
        if (rows[i][0] == INT64_MAX) --rows[i][0];
        rows[i][1] = rows[i][0] + !active[i];
        if (!correct(rows[i])) return 4;
    }
#endif
#ifdef REPORT_GUARD
    int present_rows = 0;
    for (int i = 0; i < ROWS; ++i) present_rows += rows[i][0] >= rows[i][1];
#ifdef GUARD_PERCENT
    if (present_rows != target) return 5;
#endif
#endif
    const uint64_t start = clock_ns();
    for (int pass = 0; pass < PASSES; ++pass)
        for (int i = 0; i < ROWS; ++i)
            raspel_eval(rows[i], 3, out, WORDS);
    const uint64_t elapsed = clock_ns() - start;
#ifdef REPORT_GUARD
    printf("%d ", present_rows);
#endif
    printf("%.6f\n", (double)elapsed / (ROWS * PASSES));
    return 0;
}
