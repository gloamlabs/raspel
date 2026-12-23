//! Synthetic process with an independently calculable disclosure boundary.
use raspel::api::{TransitionRow, WeightedShift};

pub const SILENT: &str = "reveal false to shop;";
pub const SIGNAL: &str = "input signal: Bool; reveal signal to shop;";
pub const MATCH: &str = "input signal: Bool; input memory: Bool; reveal signal == memory to shop;";

pub fn policy(limit: &str) -> String {
    format!(
        "input signal: Bool; input secret: Bool; input memory: Bool;
        measure density if secret == memory {{ 3 }} else {{ 1 }};
        observer shop budget 2; allow shop signal; allow shop signal == memory;
        max_lift shop {limit} of secret;"
    )
}

pub fn kernel() -> Vec<TransitionRow> {
    // Initial secret and memory have correlation 1/2. Memory retains half
    // its correlation per tick. The signal copies one quarter of the old
    // memory in expectation. The new secret is always independent.
    let states = (0..8)
        .map(|i| (i / 4, (i / 2) % 2, i % 2))
        .collect::<Vec<_>>();
    states
        .iter()
        .map(|&(a, b, c)| TransitionRow {
            from: vec![(a, a), (b, b), (c, c)],
            branches: states
                .iter()
                .map(|&(x, y, z)| WeightedShift {
                    by: vec![x - a, y - b, z - c],
                    weight: (4 + (2 * c - 1) * ((2 * x - 1) + 2 * (2 * z - 1))) as u32,
                })
                .collect(),
        })
        .collect()
}
