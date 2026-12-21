//! A sufficient width bound for a tuple of observed values, conditional
//! on a scope's baseline. This does not change the actual trace or its order.
use crate::{Program, Ty};
use std::collections::{BTreeMap, HashSet};

#[derive(PartialEq, Eq, Hash)]
enum LiteralTest {
    Label(usize), // Value number of a Bool or Text literal.
    Point(i128),  // Equality with a single integer.
    Cut(i128),    // Boundary between integers below this value and the rest.
}

// Each tested point has its own pattern. All other integers in a cut
// interval share one pattern, but the interval can be entirely points.
// The input is deduplicated, so a linear sweep after sorting suffices.
fn patterns(group: &HashSet<LiteralTest>, ty: Ty, math_int: bool) -> u64 {
    let loose = group.len() as u64 + 1;
    match ty {
        Ty::Bool => return loose.min(2),
        Ty::Text => return loose,
        Ty::Int => {}
    }
    let mut cuts = Vec::new();
    let mut points = Vec::new();
    for test in group {
        match *test {
            LiteralTest::Cut(k) => cuts.push(k),
            LiteralTest::Point(k) => points.push(k),
            LiteralTest::Label(_) => return loose,
        }
    }
    if cuts.is_empty() {
        return loose;
    }
    cuts.sort_unstable();
    points.sort_unstable();
    // All literal values fit i64. One extra integer on each side
    // represents the corresponding infinite tail in mathematical mode.
    let mut left = i128::from(i64::MIN) - i128::from(math_int);
    let end = i128::from(i64::MAX) + 1 + i128::from(math_int);
    let mut count = points.len() as u64;
    let mut first = 0;
    for right in cuts.into_iter().chain([end]) {
        let mut next = first;
        while next < points.len() && points[next] < right {
            next += 1;
        }
        if right - left > (next - first) as i128 {
            count += 1;
        }
        first = next;
        left = right;
    }
    count
}

// Upper bound on the number of tuples, represented as factor * 2^scale.
// Keeping the cardinality avoids rounding each component to whole bits.
#[derive(Clone, Copy)]
pub(super) struct Bound {
    factor: u64,
    scale: u64,
}

impl Bound {
    const ONE: Self = Self {
        factor: 1,
        scale: 0,
    };
    const UNKNOWN: Self = Self {
        factor: 1,
        scale: u64::MAX,
    };

    fn multiply(&mut self, n: u64) {
        debug_assert!(n > 0);
        let product = u128::from(self.factor) * u128::from(n);
        if let Ok(exact) = u64::try_from(product) {
            self.factor = exact;
        } else {
            // Retain 63 leading bits and round upward. A carry still fits
            // in u64. The intermediate product of two u64 values fits u128.
            let shift = product.ilog2() + 1 - 63;
            self.factor = product.div_ceil(1u128 << shift) as u64;
            self.scale = self.scale.saturating_add(u64::from(shift));
        }
    }

    // Multiply by (1 + enabled), rounding the extra outcome upward
    // to a full unit of the current scale. Never wrap a full factor.
    fn multiply_optional(&mut self, enabled: Self) {
        self.scale = self.scale.saturating_add(enabled.scale);
        match enabled.factor.checked_add(1) {
            Some(n) => self.multiply(n),
            None => self.scale = self.scale.saturating_add(64),
        }
    }

    fn bits(&self) -> u64 {
        self.scale
            .saturating_add(u64::from(u64::BITS - (self.factor - 1).leading_zeros()))
    }

    pub(super) fn capped(&self, cap: usize) -> usize {
        if self.scale >= u64::from(usize::BITS) {
            return cap;
        }
        let n = usize::try_from(self.factor).unwrap_or(usize::MAX);
        cap.min(n.saturating_mul(1usize << self.scale))
    }
}

// Each group is counted across the full source domain, even if the
// baseline or a guard happens to restrict it further.
#[derive(Default)]
struct LiteralGroups(BTreeMap<usize, HashSet<LiteralTest>>);

impl LiteralGroups {
    fn insert(&mut self, (source, test): (usize, LiteralTest)) {
        self.0.entry(source).or_default().insert(test);
    }

    fn charge(&self, bound: &mut Bound, program: &Program, math_int: bool) {
        for (&source, group) in &self.0 {
            bound.multiply(patterns(group, program.code[source].ty, math_int));
        }
    }
}

pub(crate) struct Values {
    // First register with the same typed operation and operand values.
    representative: Vec<usize>,
}

impl Values {
    pub(crate) fn new(program: &Program) -> Self {
        let representative = program.value_numbers(|_| true);
        Self { representative }
    }

    pub(crate) fn number(&self, id: usize) -> usize {
        self.representative[id]
    }

    // Group tests only when the other operand is a fixed literal.
    // This identifies partitions for counting, never interchangeable values.
    fn literal_test(&self, program: &Program, id: usize) -> Option<(usize, LiteralTest)> {
        let inst = &program.code[id];
        let [a, b] = *inst.args.as_slice() else {
            return None;
        };
        let (source, literal, reversed) = if program.code[a].op.starts_with("const ") {
            (b, a, true)
        } else {
            (a, b, false)
        };
        let raw = program.code[literal].op.strip_prefix("const ")?;
        let test = match inst.op.as_str() {
            "==" | "!=" if program.code[literal].ty == Ty::Int => {
                LiteralTest::Point(i128::from(raw.parse::<i64>().ok()?))
            }
            "==" | "!=" => LiteralTest::Label(self.number(literal)),
            op @ ("<" | "<=" | ">" | ">=") => {
                // x > k and x <= k split at k+1. Reversing the operands
                // interchanges the two cases. Widen before adding one.
                let successor = matches!(op, ">" | "<=") ^ reversed;
                LiteralTest::Cut(i128::from(raw.parse::<i64>().ok()?) + i128::from(successor))
            }
            _ => return None,
        };
        Some((self.number(source), test))
    }

    // An ordered choice has exactly the truth value of one comparison.
    // Use that comparison for counting only. Keep the original registers
    // for presence, baseline knowledge and exact witness queries.
    fn counted_test(&self, program: &Program, id: usize) -> Option<(usize, LiteralTest)> {
        let selected = self.ordered_choice(program, id).unwrap_or(id);
        self.literal_test(program, selected)
    }

    pub(super) fn cut(&self, program: &Program, id: usize) -> Option<(usize, i128)> {
        match self.literal_test(program, id)? {
            (source, LiteralTest::Cut(k)) => Some((source, k)),
            _ => None,
        }
    }

    // Number of possible labels for a select after fixing the baseline
    // and earlier charged answers. None means no finite shortcut.
    fn choices(&self, args: &[usize], sizes: &[Option<u64>]) -> Option<u64> {
        let [guard, left, right] = *args else {
            return None;
        };
        let [g, a, b] = [guard, left, right].map(|r| self.number(r));
        let (x, y) = (sizes[a]?, sizes[b]?);
        if a == b || sizes[g] == Some(1) {
            Some(x.max(y))
        } else {
            x.checked_add(y)
        }
    }

    // A subset with exactly the same equality relation, conditional on
    // the baseline. This uses exact typed values, never cardinality bounds.
    fn basis(&self, program: &Program, baseline: &[usize], columns: &[usize]) -> Vec<usize> {
        if columns.len() <= 1 {
            return columns.to_vec();
        }
        let mut known = vec![false; program.code.len()];
        let mut keep = vec![false; program.code.len()];
        for &r in baseline {
            known[self.number(r)] = true;
        }
        for &r in columns {
            keep[self.number(r)] = true;
        }
        // Decide in dependency order. A requested operand may appear
        // later in the trace. Never infer an operand from its result.
        for (r, inst) in program.code.iter().enumerate() {
            if self.number(r) != r {
                continue;
            }
            if known[r]
                || inst.op.starts_with("const ")
                || (!inst.args.is_empty() && inst.args.iter().all(|&a| known[self.number(a)]))
            {
                known[r] = true;
                keep[r] = false;
            } else if keep[r] {
                known[r] = true;
            }
        }
        // Retain first occurrences in their original relative order.
        columns
            .iter()
            .copied()
            .filter(|&r| std::mem::take(&mut keep[self.number(r)]))
            .collect()
    }

    pub(super) fn projection(
        &self,
        program: &Program,
        base: &[usize],
        trace: &[usize],
    ) -> (Vec<usize>, Vec<usize>) {
        let baseline = self.basis(program, &[], base);
        let observed = self.basis(program, &baseline, trace);
        (baseline, observed)
    }

    pub(super) fn bits(
        &self,
        program: &Program,
        baseline: &[usize],
        columns: &[usize],
        math_int: bool,
    ) -> u64 {
        self.bound(program, baseline, columns, math_int).bits()
    }

    // Values fixed in each cell of this baseline. Unlike the sizes used
    // for sequential charging, this closure never includes paid answers.
    // It follows dependencies forward only, even for a known compound fact.
    fn fixed_by(&self, program: &Program, baseline: &[usize]) -> Vec<bool> {
        let mut fixed = vec![false; program.code.len()];
        for &id in baseline {
            fixed[self.number(id)] = true;
        }
        for (id, inst) in program.code.iter().enumerate() {
            if id == self.number(id)
                && (inst.op.starts_with("const ")
                    || (!inst.args.is_empty() && inst.args.iter().all(|&a| fixed[self.number(a)])))
            {
                fixed[id] = true;
            }
        }
        fixed
    }

    // Compare two covers of the same paid Boolean tuple. The first
    // counts bare literal tests jointly and other Booleans separately.
    // The second also counts masked tests together with their exact
    // guard. An inactive group has one fixed vector. An active group
    // has at most the product of its source pattern counts.
    fn charge_booleans(
        &self,
        program: &Program,
        baseline: &[usize],
        paid: &[usize],
        initial: Bound,
        math_int: bool,
    ) -> Bound {
        let mut fixed = None;
        let mut shared = LiteralGroups::default();
        let mut guarded = BTreeMap::<usize, LiteralGroups>::new();
        let mut covered = HashSet::new();
        for &id in paid {
            let inst = &program.code[id];
            let [guard, value, pad] = *inst.args.as_slice() else {
                continue;
            };
            if inst.op != "select" || !program.code[pad].op.starts_with("const ") {
                continue;
            }
            if let Some(test) = self.counted_test(program, value) {
                let key = self.number(guard);
                let known = fixed.get_or_insert_with(|| self.fixed_by(program, baseline));
                if known[key] {
                    // In each baseline cell the mask either passes the
                    // test or yields a constant. Counting the joint tests
                    // covers both, even across different fixed guards.
                    shared.insert(test);
                } else {
                    // A fixed test can still disclose presence. Keep the
                    // guard group even if it has no varying tests.
                    let group = guarded.entry(key).or_default();
                    if !known[self.number(value)] {
                        group.insert(test);
                    }
                }
                covered.extend([key, id]);
            }
        }

        // Only the guard and masked result can be covered by a group.
        // An independently observed comparison still needs its own charge.
        let count = |skip: &HashSet<usize>, mut tests: LiteralGroups| {
            let mut bound = initial;
            for &id in paid {
                if skip.contains(&id) {
                    continue;
                }
                if let Some(test) = self.counted_test(program, id) {
                    tests.insert(test);
                } else {
                    bound.scale = bound.scale.saturating_add(1);
                }
            }
            tests.charge(&mut bound, program, math_int);
            bound
        };
        let plain = count(&HashSet::new(), LiteralGroups::default());
        if covered.is_empty() {
            return plain;
        }

        let mut bound = count(&covered, shared);
        for group in guarded.values() {
            let mut enabled = Bound::ONE;
            group.charge(&mut enabled, program, math_int);
            bound.multiply_optional(enabled);
        }
        // Budget proofs use bits. Exact searches use the capped count.
        if (bound.bits(), bound.capped(usize::MAX)) < (plain.bits(), plain.capped(usize::MAX)) {
            bound
        } else {
            plain
        }
    }

    pub(super) fn bound(
        &self,
        program: &Program,
        baseline: &[usize],
        columns: &[usize],
        math_int: bool,
    ) -> Bound {
        let class = &self.representative;
        let mut sizes = vec![None; class.len()];
        let mut requested = vec![false; class.len()];
        for &id in baseline {
            sizes[class[id]] = Some(1);
        }
        for &id in columns {
            requested[class[id]] = true;
        }

        // Visit each class in dependency order. Pay for a requested value
        // only if it cannot be reconstructed from the baseline, constants
        // and earlier paid values. Learning a result never marks its inputs.
        let mut bound = Bound::ONE;
        let mut booleans = Vec::new();
        for (id, inst) in program.code.iter().enumerate() {
            if id != class[id] || sizes[id] == Some(1) {
                continue;
            }
            if inst.op.starts_with("const ")
                || (!inst.args.is_empty()
                    && inst.args.iter().all(|&arg| sizes[class[arg]] == Some(1)))
            {
                sizes[id] = Some(1);
                continue;
            }
            if inst.op == "select" && inst.ty != Ty::Bool {
                sizes[id] = self.choices(&inst.args, &sizes);
            }
            if requested[id] {
                match inst.ty {
                    Ty::Bool => booleans.push(id),
                    Ty::Int | Ty::Text => match sizes[id] {
                        Some(n) => bound.multiply(n),
                        None if inst.ty == Ty::Int && !math_int => {
                            bound.scale = bound.scale.saturating_add(64);
                        }
                        None => return Bound::UNKNOWN,
                    },
                }
                sizes[id] = Some(1);
            }
        }
        self.charge_booleans(program, baseline, &booleans, bound, math_int)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;
    use std::collections::HashMap;

    #[test]
    fn cardinality_rounds_up_even_across_word_boundaries() {
        let mut bound = Bound::ONE;
        let mut exact = 1u128;
        for _ in 1..=80 {
            exact *= 3;
            bound.multiply(3);
            assert!(u128::from(bound.factor) >= exact.div_ceil(1u128 << bound.scale));
            assert_eq!(
                bound.bits(),
                u64::from(u128::BITS - (exact - 1).leading_zeros())
            );
            assert_eq!(bound.capped(17), exact.min(17) as usize);
        }
        let mut carry = Bound::ONE;
        carry.multiply(u64::MAX);
        carry.multiply(u64::MAX);
        assert_eq!((carry.factor, carry.scale), (1 << 63, 65));
        assert_eq!(carry.bits(), 128);
        assert_eq!(carry.capped(17), 17);
        assert_eq!(Bound::UNKNOWN.capped(17), 17);
    }

    #[test]
    fn exact_syntax_shares_values_but_does_not_invert_dependencies() {
        let graph = parser(
            "input n: Int; input m: Int;
            reveal n >= 2 to o; reveal n >= 2 to o; reveal !(n >= 2) to o;
            reveal m >= 2 to o; reveal n >= 3 to o; reveal n to o;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&graph);
        let ids: Vec<_> = graph.releases.iter().map(|r| r.reg).collect();
        assert_eq!(values.bits(&graph, &[], &ids[..3], true), 1);
        assert_eq!(values.bits(&graph, &[], &ids[..5], true), 3);
        assert_eq!(values.bits(&graph, &ids[..1], &ids[5..], true), u64::MAX);
        assert_eq!(values.bits(&graph, &ids[5..], &ids[..3], true), 0);
        assert_eq!(values.bits(&graph, &ids[5..], &ids, true), 1);
        assert_eq!(values.bits(&graph, &[], &ids, false), 65);
    }

    #[test]
    fn conditional_label_counts_cover_every_baseline_and_projection() {
        let graph = parser(
            "input x: Int; input y: Int; input g: Bool;
            let a = if x < 1 { 0 } else { 1 };
            let b = if y < 1 { 2 } else { 3 };
            let c = if g { a } else { b };
            reveal x to r; reveal y to r; reveal g to r;
            reveal a to r; reveal b to r; reveal c to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&graph);
        let ids: Vec<_> = graph.releases.iter().map(|r| r.reg).collect();
        assert_eq!(values.bits(&graph, &[], &ids[5..], true), 2);
        assert_eq!(values.bits(&graph, &ids[2..3], &ids[5..], true), 1);
        assert_eq!(values.bits(&graph, &ids[..3], &ids[5..], true), 0);
        // Enumerate a concrete model independently of value numbering.
        let mut rows = Vec::new();
        for x in 0usize..3 {
            for y in 0usize..3 {
                for g in 0usize..2 {
                    let a = usize::from(x >= 1);
                    let b = 2 + usize::from(y >= 1);
                    rows.push([x, y, g, a, b, if g == 1 { a } else { b }]);
                }
            }
        }
        let projection = |mask: usize| {
            ids.iter()
                .enumerate()
                .filter_map(|(i, &r)| (mask & (1 << i) != 0).then_some(r))
                .collect::<Vec<_>>()
        };
        let project = |row: &[usize; 6], mask: usize| {
            row.iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .fold(0usize, |v, (_, label)| v * 4 + label)
        };
        for base in 0..64 {
            for tuple in 0..64 {
                let cap = values
                    .bound(&graph, &projection(base), &projection(tuple), true)
                    .capped(rows.len());
                let mut groups = HashMap::new();
                for row in &rows {
                    let labels = groups
                        .entry(project(row, base))
                        .or_insert_with(std::collections::HashSet::new);
                    labels.insert(project(row, tuple));
                    assert!(labels.len() <= cap, "base={base} tuple={tuple}");
                }
            }
        }
    }

    #[test]
    fn overflowing_label_counts_never_wrap_into_a_small_bound() {
        let values = Values {
            representative: vec![0, 1, 2],
        };
        assert_eq!(
            values.choices(&[0, 1, 2], &[None, Some(u64::MAX), Some(1)]),
            None
        );
        assert_eq!(values.choices(&[0, 1, 2], &[None, None, Some(1)]), None);
    }

    #[test]
    fn integer_patterns_match_all_subsets_at_both_machine_edges() {
        // Six adjacent points, seven cuts including the two outside edges.
        // The representatives include both infinite tails in math mode.
        for start in [i128::from(i64::MIN), i128::from(i64::MAX) - 5] {
            for mask in 0u16..1 << 13 {
                let mut group = HashSet::new();
                for i in 0..7 {
                    if mask & (1 << i) != 0 {
                        group.insert(LiteralTest::Cut(start + i));
                    }
                    if i < 6 && mask & (1 << (7 + i)) != 0 {
                        group.insert(LiteralTest::Point(start + i));
                    }
                }
                for math in [false, true] {
                    let answers: HashSet<_> = (start - 1..=start + 6)
                        .filter(|&x| math || i64::try_from(x).is_ok())
                        .map(|x| {
                            let mut row = 0u16;
                            for i in 0..7 {
                                row |= u16::from(x >= start + i) << i;
                                if i < 6 {
                                    row |= u16::from(x == start + i) << (7 + i);
                                }
                            }
                            row & mask
                        })
                        .collect();
                    assert_eq!(
                        patterns(&group, Ty::Int, math),
                        answers.len() as u64,
                        "start={start} mask={mask} math={math}"
                    );
                }
            }
        }
    }

    #[test]
    fn optional_counts_round_up_at_the_factor_limit() {
        let mut full = Bound::ONE;
        full.multiply_optional(Bound {
            factor: u64::MAX,
            scale: 0,
        });
        assert_eq!((full.factor, full.scale), (1, 64));
        let mut scaled = Bound::ONE;
        scaled.multiply_optional(full);
        assert_eq!(scaled.bits(), 65);
        assert_eq!(scaled.capped(17), 17);
    }

    #[test]
    fn masked_tests_cover_all_baselines_and_subsets() {
        let graph = parser(
            "input x: Int; input g: Bool; input h: Bool;
             reveal g to r; reveal h to r;
             reveal x >= 1 to r when g; reveal 2 <= x to r when g;
             reveal x >= 1 to r;
             reveal if h { x == 1 } else { true } to r;
             reveal if g { x >= 1 } else { h } to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&graph);
        let ids = |mask: usize| {
            graph
                .releases
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, r)| r.reg)
                .collect::<Vec<_>>()
        };
        let mut rows = Vec::new();
        for x in 0..=2 {
            for g in [false, true] {
                for h in [false, true] {
                    let row = [
                        g,
                        h,
                        g && x >= 1,
                        g && x >= 2,
                        x >= 1,
                        !h || x == 1,
                        if g { x >= 1 } else { h },
                    ];
                    rows.push(
                        row.iter()
                            .enumerate()
                            .fold(0usize, |v, (i, &b)| v | (usize::from(b) << i)),
                    );
                }
            }
        }
        for base in 0..128 {
            for trace in 0..128 {
                let cap = values
                    .bound(&graph, &ids(base), &ids(trace), false)
                    .capped(rows.len());
                let mut cells = [0u128; 128];
                for &row in &rows {
                    cells[row & base] |= 1 << (row & trace);
                    assert!(
                        cells[row & base].count_ones() as usize <= cap,
                        "{base} {trace}"
                    );
                }
            }
        }
        // Two ordered cuts give three present vectors plus one absence.
        assert_eq!(values.bound(&graph, &[], &ids(0b1101), false).capped(17), 4);
        // With g fixed, at most three vectors remain. Sharing the first
        // comparison with an unmasked release adds no further pattern.
        assert_eq!(
            values
                .bound(&graph, &ids(1), &ids(0b11101), false)
                .capped(17),
            3
        );
        // Knowing the test instead still leaves two distinct tag values.
        assert_eq!(
            values
                .bound(&graph, &ids(0b10000), &ids(0b101), false)
                .capped(17),
            2
        );
    }

    #[test]
    fn mixed_thresholds_bound_all_joint_answers() {
        let graph = parser(
            "input x: Int; input y: Int;
            reveal x >= 1 to a; reveal 1 >= x to a; reveal 3 > x to a;
            reveal x > 3 to a; reveal x < 7 to a; reveal x <= 8 to a;
            reveal y >= 2 to a; reveal x == 1 to a; reveal x < y to a;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&graph);
        let ids: Vec<_> = graph.releases.iter().map(|r| r.reg).collect();
        assert_eq!(values.bits(&graph, &[], &ids[..6], true), 3);
        assert_eq!(values.bits(&graph, &[], &ids, true), 5);
        let mut rows = Vec::new();
        for x in -1..=10 {
            for y in -1..=10 {
                let answers = [
                    x >= 1,
                    1 >= x,
                    3 > x,
                    x > 3,
                    x < 7,
                    x <= 8,
                    y >= 2,
                    x == 1,
                    x < y,
                ];
                rows.push(
                    answers
                        .iter()
                        .enumerate()
                        .fold(0usize, |row, (i, &v)| row | (usize::from(v) << i)),
                );
            }
        }
        for mask in 0usize..512 {
            let cols: Vec<_> = ids
                .iter()
                .enumerate()
                .filter_map(|(i, &id)| (mask & (1 << i) != 0).then_some(id))
                .collect();
            let cap = values.bound(&graph, &[], &cols, true).capped(rows.len());
            let answers: std::collections::HashSet<_> = rows.iter().map(|row| row & mask).collect();
            assert!(answers.len() <= cap, "mask={mask}");
        }
    }

    #[test]
    fn never_underestimate_any_subset_of_three_boolean_inputs() {
        // All 2^6 baselines against all 2^6 requested subsets, checked
        // independently by enumerating every row of the Boolean model.
        let graph = parser(
            "input x: Bool; input y: Bool; input z: Bool;
            reveal x to a; reveal y to a; reveal z to a; reveal x && y to a;
            reveal !(x && y) to a; reveal if z { x && y } else { false } to a;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&graph);
        let ids = |mask: usize| {
            graph
                .releases
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, r)| r.reg)
                .collect::<Vec<_>>()
        };
        let rows: Vec<usize> = (0usize..8)
            .map(|v| {
                let both = usize::from(v & 3 == 3);
                v | both << 3 | (1 - both) << 4 | usize::from(v == 7) << 5
            })
            .collect();
        for b in 0..64 {
            for t in 0..64 {
                // Compare both equivalence relations on all 64 pairs
                // of concrete worlds, including traces that reveal their
                // own operands and baselines containing compound facts.
                let (base, trace) = values.projection(&graph, &ids(b), &ids(t));
                let mask = |columns: &[usize]| {
                    graph.releases.iter().enumerate().fold(0, |m, (i, r)| {
                        m | (usize::from(columns.contains(&r.reg)) << i)
                    })
                };
                let (mb, mt) = (mask(&base), mask(&trace));
                for x in &rows {
                    for y in &rows {
                        let diff = x ^ y;
                        assert_eq!(diff & b == 0, diff & mb == 0);
                        assert_eq!(diff & (b | t) == 0, diff & (mb | mt) == 0);
                    }
                }
                let bits = values.bits(&graph, &ids(b), &ids(t), false);
                let mut groups = [0u64; 64];
                for row in &rows {
                    groups[row & b] |= 1 << (row & t);
                }
                for outcomes in groups {
                    assert!(u64::from(outcomes.count_ones()) <= 1 << bits, "b={b} t={t}");
                }
            }
        }
    }
}
