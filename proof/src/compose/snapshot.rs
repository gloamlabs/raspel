//! A local checkpoint, never a certificate. The host must protect integrity,
//! freshness and the binding to the actual fixed inputs. Only the newly
//! verified operand supplies knowledge and target metadata during recovery.
use super::{intersects, Cell, Result, Span, Summary, LIMIT, MAX_CELLS, MAX_PAIRS};

pub const MAX_SNAPSHOT: usize = 1_048_576;
const MAGIC: &[u8] = b"RSPH";
const INVALID: &str = "invalid disclosure checkpoint";

fn header(policy: &str, id: &str, version: u8) -> Result<Vec<u8>> {
    if id.is_empty() || id.len() > 512 {
        return Err(INVALID);
    }
    let mut bytes = MAGIC.to_vec();
    bytes.push(version);
    for text in [id, policy] {
        bytes.extend((text.len() as u32).to_le_bytes());
        bytes.extend(text.as_bytes());
    }
    Ok(bytes)
}

fn take<const N: usize>(data: &mut &[u8]) -> Result<[u8; N]> {
    let (part, rest) = data.split_at_checked(N).ok_or(INVALID)?;
    *data = rest;
    part.try_into().map_err(|_| INVALID)
}

impl Summary {
    /// Save to trusted local storage. This frame contains policy, subject
    /// ID, boxes and class numbers. No historical source or module is needed.
    pub fn snapshot(&self, id: &str) -> Result<Vec<u8>> {
        let mut bytes = header(&self.policy, id, self.version())?;
        bytes.extend((self.cells.len() as u32).to_le_bytes());
        for cell in &self.cells {
            for axis in &cell.axes {
                bytes.extend(axis.0.to_le_bytes());
                bytes.extend(axis.1.to_le_bytes());
            }
            for &label in &cell.labels {
                bytes.extend(label.to_le_bytes());
            }
        }
        if bytes.len() > MAX_SNAPSHOT {
            return Err(LIMIT);
        }
        Ok(bytes)
    }

    /// Join this verified candidate with a checkpoint from the host's
    /// trusted, rollback-protected store. Never accept a producer's checkpoint.
    pub fn after_trusted_snapshot(&self, id: &str, frame: &[u8]) -> Result<Self> {
        if frame.len() > MAX_SNAPSHOT {
            return Err(INVALID);
        }
        let mut data = frame
            .strip_prefix(header(&self.policy, id, self.version())?.as_slice())
            .ok_or(INVALID)?;
        let count = u32::from_le_bytes(take(&mut data)?) as usize;
        if !(1..=MAX_CELLS).contains(&count)
            || data.len() != count * (16 * self.inputs + 4 * self.rules.len())
        {
            return Err(INVALID);
        }
        let mut old: Vec<Cell> = Vec::with_capacity(count);
        let mut next = vec![0; self.rules.len()];
        for _ in 0..count {
            let mut axes = vec![];
            for _ in 0..self.inputs {
                let lo = i64::from_le_bytes(take(&mut data)?);
                let hi = i64::from_le_bytes(take(&mut data)?);
                if lo > hi {
                    return Err(INVALID);
                }
                axes.push(Span(lo, hi));
            }
            let overlaps = if self.inputs == 1 {
                old.last().is_some_and(|c| c.axes[0].1 >= axes[0].0)
            } else {
                old.iter().any(|c| intersects(&c.axes, &axes))
            };
            if overlaps || old.last().is_some_and(|prev| prev.axes >= axes) {
                return Err(INVALID);
            }
            let mut labels = vec![];
            for first_unused in &mut next {
                let label = u32::from_le_bytes(take(&mut data)?);
                if label > *first_unused {
                    return Err(INVALID);
                }
                if label == *first_unused {
                    *first_unused += 1;
                }
                labels.push(label);
            }
            old.push(Cell {
                axes,
                labels,
                facts: vec![],
            });
        }
        // No input can disappear from the new check. Compare both covers
        // geometrically, without multiplying potentially 1024-bit volumes.
        if self.inputs == 1 {
            if runs(&self.cells) != runs(&old) {
                return Err(INVALID);
            }
        } else {
            let mut work = MAX_PAIRS * 4;
            subset(&self.cells, &old, &mut work)?;
            subset(&old, &self.cells, &mut work)?;
        }
        self.refine(&old)
    }
}

fn runs(cells: &[Cell]) -> Vec<Span> {
    let mut axes: Vec<_> = cells.iter().map(|c| c.axes[0]).collect();
    axes.dedup_by(|right, left| {
        if left.1.checked_add(1) == Some(right.0) {
            left.1 = right.1;
            true
        } else {
            false
        }
    });
    axes
}

fn subset(a: &[Cell], b: &[Cell], work: &mut usize) -> Result<()> {
    if a.len() * b.len() > MAX_PAIRS {
        return Err(LIMIT);
    }
    for cell in a {
        let mut remaining = vec![cell.axes.clone()];
        for other in b {
            if remaining.is_empty() {
                break;
            }
            *work = work.checked_sub(1).ok_or(LIMIT)?;
            if !intersects(&cell.axes, &other.axes) {
                continue;
            }
            *work = work.checked_sub(remaining.len()).ok_or(LIMIT)?;
            let mut next = vec![];
            for mut piece in remaining {
                if !intersects(&piece, &other.axes) {
                    next.push(piece);
                    continue;
                }
                // Peel off slabs outside the intersection. What remains
                // after the final axis is covered by this other box.
                for (i, axis) in other.axes.iter().enumerate() {
                    if piece[i].0 < axis.0 {
                        let mut left = piece.clone();
                        left[i].1 = axis.0 - 1;
                        next.push(left);
                        piece[i].0 = axis.0;
                    }
                    if piece[i].1 > axis.1 {
                        let mut right = piece.clone();
                        right[i].0 = axis.1 + 1;
                        next.push(right);
                        piece[i].1 = axis.1;
                    }
                }
                if next.len() > MAX_CELLS {
                    return Err(LIMIT);
                }
            }
            remaining = next;
        }
        if !remaining.is_empty() {
            return Err(INVALID);
        }
    }
    Ok(())
}
