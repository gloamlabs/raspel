#![no_std]

#[cfg(custom_slots)]
const SLOTS: usize = include!("slots.rs");
#[cfg(not(custom_slots))]
const SLOTS: usize = if cfg!(fanout) { 128 } else { 1 };

/// # Safety
/// For matching non-null shapes the caller provides three readable and
/// 2 * SLOTS writable aligned i64 words, as in compiler/include/raspel.h.
#[no_mangle]
pub unsafe extern "C" fn raspel_eval(input: *const i64, n: u64, out: *mut i64, words: u64) -> i32 {
    if input.is_null() || out.is_null() || n != 3 || words != 2 * SLOTS as u64 {
        return 2;
    }
    let (bid, reserve) = (*input, *input.add(1));
    if bid < 0 || reserve < 0 {
        return 2;
    }
    #[cfg(routed)]
    let clears = {
        let pivot = *input.add(2);
        if bid >= pivot {
            pivot >= reserve || bid >= reserve
        } else {
            pivot >= reserve && bid >= reserve
        }
    };
    #[cfg(not(routed))]
    let clears = bid >= reserve;
    for i in 0..SLOTS {
        *out.add(2 * i) = 1;
        *out.add(2 * i + 1) = i64::from(clears);
    }
    0
}
