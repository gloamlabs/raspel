//! A finite order embedding for the live integers of one invocation.
//! All live integer values originate at literals or arguments. Select
//! can only forward one of them, so order and equality suffice.
use super::{Program, Result, Ty, Value};

#[derive(Default)]
pub(super) struct Order {
    literals: Vec<i64>,
    // Reserve this many codes before each literal and above the last.
    capacity: usize,
    inputs: Vec<i64>,
}

impl Order {
    pub(super) fn from_slice(program: &Program, uses: &[usize]) -> Result<Option<Self>> {
        let mut order = Self::default();
        for (inst, &n) in program.code.iter().zip(uses) {
            if n == 0 || inst.ty != Ty::Int {
                continue;
            }
            if let Some(raw) = inst.op.strip_prefix("const ") {
                order
                    .literals
                    .push(raw.parse().map_err(|_| "invalid integer literal")?);
            } else if inst.op.starts_with("input ") {
                order.capacity += 1;
            } else if inst.op != "select" {
                return Ok(None);
            }
        }
        if order.literals.is_empty() {
            return Ok(None);
        }
        order.literals.sort_unstable();
        order.literals.dedup();
        Ok(Some(order))
    }

    pub(super) fn bind(&mut self, args: &[usize], regs: &[Value<'_>]) -> Result<()> {
        self.inputs = args
            .iter()
            .filter_map(|&id| match regs[id] {
                Value::Int(n) => Some(n),
                _ => None,
            })
            .collect();
        if self.inputs.len() != self.capacity {
            return Err("invalid Wasm integer argument count".into());
        }
        self.inputs.sort_unstable();
        self.inputs.dedup();
        Ok(())
    }

    pub(super) fn encode(&self, n: i64) -> Result<i64> {
        // Every gap has room for all input ranks, even if the whole
        // tuple falls between two consecutive literals. Equal arguments
        // share a code, including arguments equal to a literal.
        let (gap, offset) = match self.literals.binary_search(&n) {
            Ok(i) => (i, self.capacity),
            Err(i) => (
                i,
                self.inputs
                    .binary_search(&n)
                    .map_err(|_| "unknown Wasm integer")?,
            ),
        };
        // Bounded by MAX_REGS * (MAX_INPUTS + 1) + MAX_INPUTS.
        Ok((gap * (self.capacity + 1) + offset) as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_preserve_signed_order_for_ties_gaps_and_extremes() {
        let domain = [i64::MIN, -10, -9, -1, 0, 1, 9, 10, i64::MAX];
        for x in domain {
            for y in domain {
                let mut order = Order {
                    literals: vec![-10, 0, 10],
                    capacity: 3,
                    inputs: vec![],
                };
                order
                    .bind(
                        &[0, 1, 2, 3],
                        &[
                            Value::Int(y),
                            Value::Bool(false),
                            Value::Int(x),
                            Value::Int(x),
                        ],
                    )
                    .unwrap();
                let points = [x, y, -10, 0, 10];
                for a in points {
                    for b in points {
                        assert_eq!(
                            a.cmp(&b),
                            order.encode(a).unwrap().cmp(&order.encode(b).unwrap())
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn one_gap_fits_the_entire_argument_list() {
        let n = super::super::MAX_INPUTS;
        let mut order = Order {
            literals: vec![i64::MIN, i64::MAX],
            capacity: n,
            inputs: vec![],
        };
        let args: Vec<_> = (0..n).rev().collect();
        let regs: Vec<_> = (0..n).map(|x| Value::Int(x as i64)).collect();
        order.bind(&args, &regs).unwrap();
        let mut last = order.encode(i64::MIN).unwrap();
        for i in 0..n {
            let next = order.encode(i as i64).unwrap();
            assert!(last < next);
            last = next;
        }
        assert!(last < order.encode(i64::MAX).unwrap());
        assert!(order.encode(-1).is_err());
    }
}
