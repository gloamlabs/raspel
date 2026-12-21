#![no_std]

#[cfg(custom_slots)]
const SLOTS: usize = include!("slots.rs");
#[cfg(not(custom_slots))]
const SLOTS: usize = 16;
#[cfg(custom_stride)]
const STRIDE: i64 = include!("stride.rs");
#[cfg(not(any(custom_stride, table)))]
const STRIDE: i64 = 1;

#[cfg(custom_stride)]
const PERIOD: usize = include!("period.rs");
#[cfg(not(any(custom_stride, table)))]
const PERIOD: usize = 1;

#[cfg(table)]
include!("cuts.rs");

/// # Safety
/// For matching non-null shapes the caller supplies three readable and
/// 2 * SLOTS writable aligned i64 words, as in compiler/include/raspel.h.
#[no_mangle]
pub unsafe extern "C" fn raspel_eval(input: *const i64, n: u64, out: *mut i64, words: u64) -> i32 {
    if input.is_null() || out.is_null() || n != 3 || words != 2 * SLOTS as u64 {
        return 2;
    }
    let (reading, ceiling) = (*input, *input.add(2));
    if reading > ceiling {
        return 2;
    }
    #[cfg(routed)]
    let pivot = *input.add(1);
    let present = !cfg!(guarded) || reading >= *input.add(1);
    #[cfg(translated)]
    const BLOCK: usize = include!("width.rs");
    #[cfg(table_blocked)]
    const BLOCK: usize = include!("table_width.rs");
    #[cfg(any(translated, table_blocked))]
    let tail = SLOTS / BLOCK * BLOCK;
    #[cfg(not(any(translated, table_blocked)))]
    let tail = 0;
    #[cfg(table_blocked)]
    for (block, cuts) in CUTS.chunks_exact(BLOCK).enumerate() {
        for (lane, &cut) in cuts.iter().enumerate() {
            let i = block * BLOCK + lane;
            *out.add(2 * i) = i64::from(present);
            *out.add(2 * i + 1) = i64::from(present & (reading >= cut as i64));
        }
    }
    // Every translated block repeats the first block with one common shift.
    #[cfg(translated)]
    for base in (0..tail).step_by(BLOCK) {
        let shift = base as i64 * STRIDE;
        for k in 0..BLOCK {
            let j = if cfg!(descending) { SLOTS - 1 - k } else { k };
            let first = (j as i64 + 1) * STRIDE + (j % PERIOD) as i64;
            let cut = if cfg!(descending) {
                first - shift
            } else {
                first + shift
            };
            *out.add(2 * (base + k)) = i64::from(present);
            *out.add(2 * (base + k) + 1) = i64::from(present & (reading >= cut));
        }
    }
    for i in tail..SLOTS {
        #[cfg(table)]
        let cut = CUTS[i] as i64;
        #[cfg(not(table))]
        let cut = {
            let j = if cfg!(descending) { SLOTS - i - 1 } else { i };
            (j as i64 + 1) * STRIDE + (j % PERIOD) as i64
        };
        #[cfg(routed)]
        let above = if reading >= pivot {
            pivot >= cut || reading >= cut
        } else {
            pivot >= cut && reading >= cut
        };
        #[cfg(not(routed))]
        let above = reading >= cut;
        *out.add(2 * i) = i64::from(present);
        *out.add(2 * i + 1) = i64::from(present & above);
    }
    0
}
