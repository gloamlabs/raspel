//! Recognize a comparison selected by the order of its operands.
//! Dependency analysis uses the order identity directly. Native planning
//! also asks the solver to check the proposed equality independently.
use super::{term, JointProof, Program, Rewrite, Ty, Values, REWRITE_OPTIONS};
use std::fmt::Write;

impl Values {
    // Normalize to a > b (strict) or a >= b (non-strict).
    fn comparison(&self, program: &Program, id: usize) -> Option<(usize, usize, bool)> {
        let (op, [x, y]) = program.code[id].ordered_operands()?;
        Some((self.number(x), self.number(y), op == ">"))
    }

    // If g implies p >= q in Boolean order and !g implies p <= q,
    // then "if g { p || q } else { p && q }" is exactly p. Swapping
    // the branches gives q. Both comparisons must use the same bound
    // and strictness, including at ties.
    pub(super) fn ordered_choice(&self, program: &Program, id: usize) -> Option<usize> {
        let inst = &program.code[id];
        if inst.op != "select" {
            return None;
        }
        let [guard, yes, no] = *inst.args.as_slice() else {
            return None;
        };
        let (hi, lo, _) = self.comparison(program, guard)?;
        let (yes, no) = (&program.code[yes], &program.code[no]);
        let maximum = match (yes.op.as_str(), no.op.as_str()) {
            ("||", "&&") => true,
            ("&&", "||") => false,
            _ => return None,
        };
        let pair = |args: &[usize]| [self.number(args[0]), self.number(args[1])];
        let [x, y] = pair(&yes.args);
        let other = pair(&no.args);
        if other != [x, y] && other != [y, x] {
            return None;
        }
        let (a, b, strict) = self.comparison(program, x)?;
        let (c, d, second_strict) = self.comparison(program, y)?;
        if strict != second_strict {
            return None;
        }
        // Increasing the left side makes the test easier to satisfy.
        // Increasing the right side makes it harder.
        let (larger, smaller) = if b == d {
            (a, c)
        } else if a == c {
            (d, b)
        } else {
            return None;
        };
        if (larger, smaller) == (hi, lo) {
            Some(if maximum { x } else { y })
        } else if (larger, smaller) == (lo, hi) {
            Some(if maximum { y } else { x })
        } else {
            None
        }
    }

    pub(crate) fn choice_operand(&self, program: &Program, original: usize) -> Option<usize> {
        let selected = self.ordered_choice(program, original)?;
        let yes = program.code[original].args[1];
        program.code[yes]
            .args
            .iter()
            .copied()
            .find(|&r| self.number(r) == selected)
    }

    // Abstract each distinct integer value to a fresh variable. Sharing is
    // local to one proposal and includes both sides of its equality. A
    // select, its Boolean arms and their comparisons need at most three
    // levels. Never expand an arbitrary SSA graph into a tree.
    fn abstract_term(
        &self,
        program: &Program,
        id: usize,
        vars: &mut Vec<usize>,
        depth: u8,
    ) -> Option<String> {
        let inst = &program.code[id];
        if inst.ty == Ty::Int {
            let number = self.number(id);
            let index = vars.iter().position(|&r| r == number).unwrap_or_else(|| {
                vars.push(number);
                vars.len() - 1
            });
            return Some(format!("k{index}"));
        }
        if depth == 0 {
            return None;
        }
        // Assign variables in normalized order, including when the two
        // sides of the rewrite spell a comparison in opposite directions.
        let order = inst.ordered_operands();
        let (op, operands) = match &order {
            Some((op, args)) => (*op, args.as_slice()),
            None if matches!(inst.op.as_str(), "select" | "&&" | "||") => {
                (inst.op.as_str(), inst.args.as_slice())
            }
            _ => return None,
        };
        let mut args = operands
            .iter()
            .map(|&arg| self.abstract_term(program, arg, vars, depth - 1))
            .collect::<Option<Vec<_>>>()?;
        // These are pure Boolean terms. Canonicalize only after both
        // operands share the same variable mapping as the guard and
        // replacement. The order of comparisons and select arms matters.
        if matches!(op, "&&" | "||") && args[0] > args[1] {
            args.swap(0, 1);
        }
        Some(term(op, |n| args[n].clone()))
    }

    // A candidate suggested by ordered_choice still needs an independent
    // solver proof. Ask for an arbitrary integer counterexample only when
    // every pair has the identical formula up to renaming its operands.
    // All other tuples retain the ordinary deployment-domain query.
    pub(super) fn choice_query(&self, program: &Program, proposals: &[Rewrite]) -> Option<String> {
        let formula = |p: &Rewrite| {
            if p.when.is_some()
                || self.ordered_choice(program, p.original)? != self.number(p.replacement)
            {
                return None;
            }
            let mut vars = Vec::new();
            let original = self.abstract_term(program, p.original, &mut vars, 3)?;
            let replacement = self.abstract_term(program, p.replacement, &mut vars, 3)?;
            Some((vars.len(), original, replacement))
        };
        let (first, rest) = proposals.split_first()?;
        let common = formula(first)?;
        for p in rest {
            if formula(p)? != common {
                return None;
            }
        }
        let (count, original, replacement) = common;
        let mut query = REWRITE_OPTIONS.to_owned();
        for i in 0..count {
            writeln!(query, "(declare-const k{i} Int)").unwrap();
        }
        writeln!(
            query,
            "(assert (distinct {original} {replacement}))\n(check-sat)"
        )
        .unwrap();
        Some(query)
    }
}

impl JointProof {
    // A matching release can use its own operand, so no new definition
    // or input can become live. Reconstruct both sides independently
    // and require the exact formula that the solver proved universal.
    pub(crate) fn instantiate(
        &self,
        program: &Program,
        values: &Values,
        original: usize,
    ) -> Option<usize> {
        let universal = self.universal.as_ref()?;
        let replacement = values.choice_operand(program, original)?;
        let pair = Rewrite {
            original,
            replacement,
            when: None,
        };
        (values.choice_query(program, &[pair])? == *universal).then_some(replacement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    #[test]
    fn abstract_choices_preserve_operand_sharing_and_candidate_identity() {
        let program = parser(
            "input x: Int; input y: Int; input z: Int;
             reveal if x >= y { x >= 1 || y >= 1 } else { x >= 1 && y >= 1 } to r;
             reveal x >= 1 to r;
             reveal if y >= z { y >= x || z >= x } else { y >= x && z >= x } to r;
             reveal y >= x to r;
             reveal if x >= y { x >= x || y >= x } else { x >= x && y >= x } to r;
             reveal x >= x to r;
             reveal x >= 2 to r; reveal y >= 1 to r; reveal x > 1 to r;
             reveal if x >= y { y >= 1 || x >= 1 } else { x >= 1 && y >= 1 } to r;
             reveal if x >= y { x >= 1 || y >= 1 } else { y >= 1 && x >= 1 } to r;
             reveal if x >= y { y >= 1 || x >= 1 } else { y >= 1 && x >= 1 } to r;
             reveal if x > y { x >= 1 || y >= 1 } else { x >= 1 && y >= 1 } to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&program);
        let id = |i: usize| program.releases[i].reg;
        let pair = |a, b| Rewrite {
            original: id(a),
            replacement: id(b),
            when: None,
        };
        let query = |tail| values.choice_query(&program, &[pair(0, 1), tail]);
        let smt = query(pair(2, 3)).unwrap();
        assert_eq!(smt.matches("(declare-const").count(), 3);
        assert!(smt.contains("(distinct (ite (>= k0 k1) (or (>= k0 k2) (>= k1 k2))"));
        // A valid instance whose bound is also its first operand has
        // a different sharing pattern. Leave it on the ordinary path.
        assert!(query(pair(4, 5)).is_none());
        for replacement in 6..=8 {
            assert!(query(pair(0, replacement)).is_none());
        }
        for original in 9..=11 {
            assert_eq!(query(pair(original, 1)).unwrap(), smt);
            assert!(query(pair(original, 7)).is_none());
        }
        // Strict and non-strict guards are still separate formulas.
        assert!(query(pair(12, 1)).is_none());
        let mut guarded = pair(2, 3);
        guarded.when = Some(id(1));
        assert!(query(guarded).is_none());
    }

    #[test]
    fn every_recognized_choice_agrees_on_every_weak_order() {
        type Predicate = fn(i32, i32) -> bool;
        let comparisons: [(&str, Predicate); 4] = [
            (">", |a, b| a > b),
            (">=", |a, b| a >= b),
            ("<", |a, b| a < b),
            ("<=", |a, b| a <= b),
        ];
        let mut recognized = 0;
        for (guard, g) in comparisons {
            for (left, p) in comparisons {
                for (right, q) in comparisons {
                    for (yes, no) in [("||", "&&"), ("&&", "||")] {
                        for reversed in [false, true] {
                            let second = if reversed {
                                format!("k {right} y")
                            } else {
                                format!("y {right} k")
                            };
                            let src = format!(
                                "input x: Int; input y: Int; input k: Int;
                                let a = x {left} k; let b = {second};
                                reveal a to r; reveal b to r;
                                reveal if x {guard} y {{ b {yes} a }} else {{ a {no} b }} to r;"
                            );
                            let program = parser(&src).unwrap().program().unwrap();
                            let values = Values::new(&program);
                            let result = values.ordered_choice(&program, program.releases[2].reg);
                            let Some(chosen) = result else {
                                continue;
                            };
                            recognized += 1;
                            assert!(program.releases[..2].iter().any(|s| s.reg == chosen));
                            // Three values suffice for all relative orders of x, y, k including ties.
                            for x in 0..3 {
                                for y in 0..3 {
                                    for k in 0..3 {
                                        let a = p(x, k);
                                        let b = if reversed { q(k, y) } else { q(y, k) };
                                        let op = if g(x, y) { yes } else { no };
                                        let expected = if op == "||" { a || b } else { a && b };
                                        let actual = if chosen == program.releases[0].reg {
                                            a
                                        } else {
                                            b
                                        };
                                        assert_eq!(
                                            actual, expected,
                                            "{src} at x={x}, y={y}, k={k}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(recognized, 64);
    }
}
