//! Lower consecutive, optionally guarded signed comparisons over one value.
//! Every trip count, threshold and output address is fixed at compile time.
use super::{signed_predicate, Program, Slot, Ty};
use std::fmt::Write;

const BLOCK: usize = 32;
const MIN_WIDTH: usize = 8;
const MAX_WIDTH: usize = 2 * BLOCK;
const MIN_TABLE_LEN: usize = 4 * BLOCK;

#[derive(Clone, Copy)]
enum Pattern {
    Translated { delta: i64 },
    Table { bits: usize, width: usize },
}

impl Pattern {
    // A zero-extended narrow cut is in [0, u32::MAX]. Pick a signed
    // input that fails every comparison in the run, including ties.
    // Full-width cuts and translated sums have no such range guarantee.
    fn absent_input(self, predicate: &str) -> Option<i64> {
        if !matches!(self, Self::Table { bits, .. } if bits <= 32) {
            return None;
        }
        match predicate {
            "sge" | "sgt" => Some(-1),
            "sle" | "slt" => Some(i64::MAX),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    pub source: usize,
    pub guard: Option<usize>,
    predicate: &'static str,
}

pub(super) struct Run {
    pub start: usize,
    pub end: usize,
    pub key: Key,
    // A translated loop stores just its first block. A literal
    // loop stores the complete sequence in output order.
    cuts: Vec<i64>,
    pattern: Pattern,
}

fn threshold(program: &Program, numbers: &[usize], slot: Slot) -> Option<(Key, i64)> {
    let guard = slot.tag.map(|r| numbers[r]);
    let mut inst = &program.code[slot.value];
    match (guard, slot.remask) {
        (Some(tag), false) if inst.op == "select" => {
            // Peel only a mask with this exact guard and zero padding.
            let [g, value, pad] = *inst.args.as_slice() else {
                return None;
            };
            if numbers[g] != tag || program.code[pad].op != "const false" {
                return None;
            }
            inst = &program.code[value];
        }
        (None, true) => return None,
        // A direct replacement can be proved equal on present worlds
        // or on all legal worlds. Mask both in the loop. In the latter
        // case the comparison is already false whenever the tag is zero.
        (Some(_), _) | (None, false) => {}
    }
    let (op, [a, b]) = inst.ordered_operands()?;
    let (source, literal, pred) = if program.code[b].op.starts_with("const ") {
        (a, b, signed_predicate(op)?)
    } else {
        // k > x is x < k. Preserve strictness without changing k.
        (b, a, signed_predicate(if op == ">" { "<" } else { "<=" })?)
    };
    let constant = &program.code[literal];
    if constant.ty != Ty::Int {
        return None;
    }
    let value = constant.op.strip_prefix("const ")?.parse().ok()?;
    Some((
        Key {
            source: numbers[source],
            predicate: pred,
            guard,
        },
        value,
    ))
}

// A fixed difference between corresponding lanes of adjacent blocks
// implies by induction that cut[i * width + j] = cut[j] + i * delta.
// Return the length of the matching prefix, including a partial block.
fn translated(cuts: &[i64], width: usize) -> Option<(usize, i64)> {
    debug_assert!((MIN_WIDTH..=MAX_WIDTH).contains(&width));
    let delta = cuts.get(width)?.checked_sub(cuts[0])?;
    if delta == 0 {
        return None;
    }
    let mut len = width;
    for (&prev, &next) in cuts.iter().zip(&cuts[width..]) {
        if next.checked_sub(prev) != Some(delta) {
            break;
        }
        len += 1;
    }
    (len >= 2 * width).then_some((len, delta))
}

// A local 32-lane translation can consume two blocks of a longer
// pattern and leave the rest in fragments. Prefer a single loop when
// every corresponding pair agrees, including the scalar tail.
fn whole_span(cuts: &[i64]) -> Option<(usize, i64)> {
    if cuts.len() < 2 * BLOCK {
        return None;
    }
    let widths = std::iter::once(BLOCK)
        .chain(MIN_WIDTH..BLOCK)
        .chain(BLOCK + 1..=MAX_WIDTH);
    for width in widths {
        if cuts.len() < 2 * width {
            continue;
        }
        if let Some((len, delta)) = translated(cuts, width) {
            if len == cuts.len() {
                // A run of equal cuts can cross a wide block boundary.
                // Preserve the packed-store path for those repetitions.
                if width >= super::PACK_AT
                    && cuts
                        .chunk_by(|a, b| a == b)
                        .any(|g| g.len() >= super::PACK_AT)
                {
                    return None;
                }
                return Some((width, delta));
            }
        }
    }
    None
}

// Avoid splitting a long period into unrelated local loops. A wide
// translated loop with a long tail also leaves a large scalar epilogue.
// For narrow literals a single table can cover almost the entire span.
fn periodic_run(cuts: &[i64], start: usize, key: Key) -> Option<Run> {
    let (period, delta) = whole_span(cuts)?;
    if cuts.len() % period < BLOCK {
        return Some(Run {
            start,
            end: start + cuts.len() / period * period,
            key,
            cuts: cuts[..period].to_vec(),
            pattern: Pattern::Translated { delta },
        });
    }
    // Prefer local translations for shorter periods and wide literals.
    // These cutoffs are tuning choices, independent of the input value.
    if period < BLOCK + BLOCK / 2
        || cuts.len() < MIN_TABLE_LEN
        || cuts.iter().any(|&cut| u16::try_from(cut).is_err())
    {
        return None;
    }
    // Minimize the scalar tail. Descending order breaks ties in favor
    // of a wider loop. The table stores only the complete blocks.
    let width = (BLOCK / 2..=BLOCK).rev().min_by_key(|w| cuts.len() % w)?;
    Some(table_run(cuts, start, key, width))
}

fn table_run(cuts: &[i64], start: usize, key: Key, width: usize) -> Run {
    let len = cuts.len() / width * width;
    let values = &cuts[..len];
    Run {
        start,
        end: start + len,
        key,
        cuts: values.to_vec(),
        pattern: Pattern::Table {
            bits: table_bits(values),
            width,
        },
    }
}

fn table_bits(cuts: &[i64]) -> usize {
    // Nonnegative constants can be stored in unsigned lanes.
    // Casting a negative literal to u64 forces a full-width lane.
    match cuts.iter().map(|&k| k as u64).max().unwrap_or(0) {
        0..=255 => 8,
        256..=65_535 => 16,
        65_536..=4_294_967_295 => 32,
        _ => 64,
    }
}

// Split only where the store emitter can pack an entire repeated
// value. Short ties remain in the sequence even across a block
// boundary. Round each independent span down to complete blocks.
fn remaining_runs(cuts: &[i64], base: usize, key: Key, runs: &mut Vec<Run>) {
    let mut emit = |start: usize, end: usize| {
        let span = &cuts[start..end];
        if span.len() < 2 * BLOCK {
            return;
        }
        // A period such as 17 never lines up with 32 lanes. Try a
        // bounded set of narrower widths once per remaining span.
        // Require every cut to match, including the scalar tail.
        let candidate = (MIN_WIDTH..BLOCK).find_map(|width| {
            let (len, delta) = translated(span, width)?;
            (len == span.len()).then_some((width, delta))
        });
        if let Some((width, delta)) = candidate {
            let len = span.len() / width * width;
            runs.push(Run {
                start: base + start,
                end: base + start + len,
                key,
                cuts: span[..width].to_vec(),
                pattern: Pattern::Translated { delta },
            });
        } else if span.len() >= MIN_TABLE_LEN {
            // Literal tables need a longer run to amortize the loads.
            runs.push(table_run(span, base + start, key, BLOCK));
        }
    };
    let mut start = 0;
    let mut pos = 0;
    for group in cuts.chunk_by(|a, b| a == b) {
        if group.len() >= super::PACK_AT {
            emit(start, pos);
            start = pos + group.len();
        }
        pos += group.len();
    }
    emit(start, pos);
}

pub(super) fn find(program: &Program, numbers: &[usize], slots: &[Slot]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut base = 0;
    let mut cuts = Vec::new();
    while slots.len() - base >= 2 * BLOCK {
        let Some((key, first)) = threshold(program, numbers, slots[base]) else {
            base += 1;
            continue;
        };
        // Parse a maximal sequence over the same value and predicate.
        cuts.clear();
        cuts.push(first);
        for &slot in &slots[base + 1..] {
            match threshold(program, numbers, slot) {
                Some((next, k)) if next == key => cuts.push(k),
                _ => break,
            }
        }
        if let Some(run) = periodic_run(&cuts, base, key) {
            runs.push(run);
            base += cuts.len();
            continue;
        }
        // For mixed spans, keep local 32-lane translations and search
        // unclaimed spans for narrower translations and literal tables.
        let mut pending = 0;
        let mut i = 0;
        while cuts.len() - i >= 2 * BLOCK {
            if let Some((len, delta)) = translated(&cuts[i..], BLOCK) {
                let len = len / BLOCK * BLOCK;
                remaining_runs(&cuts[pending..i], base + pending, key, &mut runs);
                runs.push(Run {
                    start: base + i,
                    end: base + i + len,
                    key,
                    cuts: cuts[i..i + BLOCK].to_vec(),
                    pattern: Pattern::Translated { delta },
                });
                i += len;
                pending = i;
            } else {
                i += 1;
            }
        }
        remaining_runs(&cuts[pending..], base + pending, key, &mut runs);
        base += cuts.len();
    }
    runs
}

impl Run {
    pub fn emit(&self, ir: &mut String, program: &Program) {
        let Self {
            start,
            end,
            key,
            ref cuts,
            pattern,
        } = *self;
        let Key {
            source,
            predicate,
            guard,
        } = key;
        let presence = guard.map_or_else(|| "1".to_owned(), |id| format!("%r{id}"));
        // A Boolean input already arrives as a validated ABI word. A
        // computed guard can mask the source once for an entire table.
        // Keep the original source available for tails and other uses.
        let computed = guard.filter(|&tag| !program.code[tag].op.starts_with("input "));
        if let Some(tag) = computed {
            writeln!(ir, "  %active{start} = trunc i64 %r{tag} to i1").unwrap();
        }
        let absent = computed.and_then(|_| pattern.absent_input(predicate));
        let operand = if let Some(value) = absent {
            writeln!(
                ir,
                "  %guarded{start} = select i1 %active{start}, i64 %r{source}, i64 {value}"
            )
            .unwrap();
            format!("%guarded{start}")
        } else {
            format!("%r{source}")
        };
        let len = end - start;
        let metadata = start + 3;
        writeln!(
            ir,
            "  br label %begin{start}
begin{start}:
  br label %bands{start}
bands{start}:
  %i{start} = phi i64 [ 0, %begin{start} ], [ %next{start}, %bands{start} ]"
        )
        .unwrap();
        if matches!(pattern, Pattern::Translated { .. }) {
            writeln!(ir, "  %delta{start} = phi i64 [ 0, %begin{start} ], [ %advance{start}, %bands{start} ]").unwrap();
        }
        writeln!(ir, "  %base{start} = shl i64 %i{start}, 1").unwrap();
        let width = match pattern {
            Pattern::Translated { .. } => cuts.len(),
            Pattern::Table { width, .. } => width,
        };
        debug_assert!(len.is_multiple_of(width));
        for (k, cut) in cuts[..width].iter().enumerate() {
            let id = start + k;
            let word = 2 * id;
            match pattern {
                Pattern::Translated { .. } => {
                    // The low 64 bits represent the checked signed cut.
                    writeln!(ir, "  %cut{id} = add i64 %delta{start}, {cut}").unwrap();
                }
                Pattern::Table { bits, .. } => {
                    // Each address depends only on the public slot index.
                    let align = bits / 8;
                    writeln!(
                        ir,
                        "  %idx{id} = add i64 %i{start}, {k}
  %literal{id} = getelementptr i{bits}, ptr @cuts{start}, i64 %idx{id}"
                    )
                    .unwrap();
                    if bits == 64 {
                        writeln!(ir, "  %cut{id} = load i64, ptr %literal{id}, align 8").unwrap();
                    } else {
                        writeln!(
                            ir,
                            "  %small{id} = load i{bits}, ptr %literal{id}, align {align}
  %cut{id} = zext i{bits} %small{id} to i64"
                        )
                        .unwrap();
                    }
                }
            }
            writeln!(ir, "  %flag{id} = icmp {predicate} i64 {operand}, %cut{id}").unwrap();
            if guard.is_none() || absent.is_some() {
                writeln!(ir, "  %val{id} = zext i1 %flag{id} to i64").unwrap();
            } else if computed.is_some() {
                writeln!(
                    ir,
                    "  %enabled{id} = and i1 %flag{id}, %active{start}
  %val{id} = zext i1 %enabled{id} to i64"
                )
                .unwrap();
            } else {
                writeln!(
                    ir,
                    "  %val{id} = select i1 %flag{id}, i64 {presence}, i64 0"
                )
                .unwrap();
            }
            writeln!(
                ir,
                "  %offset{id} = add i64 %base{start}, {word}
  %pair{id} = getelementptr i64, ptr %outputs, i64 %offset{id}
  %pay{id} = getelementptr i64, ptr %pair{id}, i64 1
  store i64 {presence}, ptr %pair{id}, align 1
  store i64 %val{id}, ptr %pay{id}, align 1"
            )
            .unwrap();
        }
        if let Pattern::Translated { delta } = pattern {
            writeln!(ir, "  %advance{start} = add i64 %delta{start}, {delta}").unwrap();
        }
        writeln!(
            ir,
            "  %next{start} = add i64 %i{start}, {width}
  %done{start} = icmp eq i64 %next{start}, {len}
  br i1 %done{start}, label %tail{start}, label %bands{start}, !llvm.loop !{metadata}
tail{start}:"
        )
        .unwrap();
    }
}

pub(super) fn definitions(ir: &mut String, runs: &[Run]) {
    if runs.is_empty() {
        return;
    }
    // Keep this manually blocked loop intact. Re-vectorization increased
    // both code size and latency for long runs on the measured ARM64 host.
    ir.push_str(
        r#"!0 = !{!"llvm.loop.unroll.disable"}
!1 = !{!"llvm.loop.vectorize.enable", i1 false}
!2 = !{!"llvm.loop.interleave.count", i32 1}
"#,
    );
    for run in runs {
        if let Pattern::Table { bits, .. } = run.pattern {
            let len = run.cuts.len();
            write!(
                ir,
                "@cuts{} = private unnamed_addr constant [{len} x i{bits}] [",
                run.start
            )
            .unwrap();
            for (i, k) in run.cuts.iter().enumerate() {
                if i != 0 {
                    ir.push_str(", ");
                }
                write!(ir, "i{bits} {k}").unwrap();
            }
            ir.push_str("], align 16\n");
        }
        let id = run.start + 3;
        writeln!(ir, "!{id} = distinct !{{!{id}, !0, !1, !2}}").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_span_bounds_width_and_preserves_repeated_values() {
        let cuts = |n: usize, period: usize| {
            (0..n)
                .map(|i| (i * 80 + i % period) as i64)
                .collect::<Vec<_>>()
        };
        assert_eq!(whole_span(&cuts(129, 41)), Some((41, 3280)));
        assert_eq!(whole_span(&cuts(128, 64)), Some((64, 5120)));
        assert_eq!(whole_span(&cuts(130, 65)), None);
        assert_eq!(whole_span(&cuts(175, 48)), Some((48, 3840)));
        assert_eq!(whole_span(&cuts(127, 64)), None);
        assert_eq!(whole_span(&cuts(128, 1)), Some((32, 2560)));
        let packed = super::super::PACK_AT;
        let equal_blocks: Vec<_> = (0..2 * packed).map(|i| (i / packed) as i64).collect();
        assert_eq!(whole_span(&equal_blocks), None);
        let mut repeated = cuts(128, 64);
        for block in repeated.as_chunks_mut::<64>().0 {
            let first = block[0];
            block[..packed].fill(first);
        }
        assert_eq!(translated(&repeated, 64), Some((128, 5120)));
        assert_eq!(whole_span(&repeated), None);
    }

    #[test]
    fn long_period_tables_bound_tail_and_literal_width() {
        let key = Key {
            source: 0,
            guard: None,
            predicate: "sge",
        };
        let run = |n: usize, period: usize| {
            let cuts: Vec<_> = (0..n).map(|i| (i * 80 + i % period) as i64).collect();
            periodic_run(&cuts, 0, key)
        };
        assert!(matches!(
            run(175, 48).unwrap().pattern,
            Pattern::Translated { .. }
        ));
        assert!(matches!(
            run(176, 48).unwrap().pattern,
            Pattern::Table {
                width: 22,
                bits: 16
            }
        ));
        assert!(run(257, 44).is_none());
        assert!(run(128, 47).is_none());
        assert!(matches!(
            run(128, 48).unwrap().pattern,
            Pattern::Table { width: 32, .. }
        ));
        let tail = run(191, 48).unwrap();
        assert_eq!(tail.end, 190);
        assert!(matches!(
            tail.pattern,
            Pattern::Table {
                width: 19,
                bits: 16
            }
        ));
        // A final scalar cut still participates in eligibility, but
        // the stored prefix determines the element type.
        let ending_at = |last: i64| {
            let cuts: Vec<_> = (0..191).rev().map(|i| last - i - i % 48).collect();
            periodic_run(&cuts, 7, key)
        };
        let narrow = ending_at(256).unwrap();
        assert_eq!((narrow.start, narrow.end, narrow.cuts.len()), (7, 197, 190));
        assert!(matches!(narrow.pattern, Pattern::Table { bits: 8, .. }));
        assert!(matches!(
            ending_at(65535).unwrap().pattern,
            Pattern::Table { bits: 16, .. }
        ));
        assert!(ending_at(65536).is_none());
        assert!(ending_at(235).is_none());
    }

    #[test]
    fn translations_check_every_difference_and_reject_wraparound() {
        for width in MIN_WIDTH..=MAX_WIDTH {
            for delta in [-101_i64, 101] {
                let mut cuts: Vec<_> = (0..5 * width + 3)
                    .map(|i| (i % width) as i64 * 13 + (i / width) as i64 * delta)
                    .collect();
                assert_eq!(translated(&cuts, width), Some((cuts.len(), delta)));
                for i in width..cuts.len() {
                    cuts[i] += 1;
                    let expected = (i >= 2 * width).then_some((i, delta));
                    assert_eq!(translated(&cuts, width), expected);
                    cuts[i] -= 1;
                }
            }
        }
        let mut cuts = [i64::MAX; 2 * BLOCK];
        cuts[BLOCK..].fill(i64::MIN);
        assert_eq!(translated(&cuts, BLOCK), None);
        cuts.reverse();
        assert_eq!(translated(&cuts, BLOCK), None);
    }
}
