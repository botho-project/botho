//! Inactive block framing shared by the journal and browser rehearsals.
use super::*;

pub(super) const BLOCK_DOMAIN: &[u8] = b"Botho CT1 research block v1\0";
const TX_DOMAIN: &[u8] = b"Botho CT1 research transaction v1\0";
pub(super) const MAX_BLOCK: usize = 20 * 1024 * 1024;

pub(super) fn transaction_id(raw: &[u8]) -> [u8; 32] {
    hash(&[TX_DOMAIN, raw])
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
pub(super) fn block_bytes(parent: &Parent, transfers: &[&[u8]]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(transfers.len()).map_err(|_| "block count")?;
    let mut out = parent.id.to_vec();
    out.extend(parent.height.to_le_bytes());
    out.extend(count.to_le_bytes());
    for tx in transfers {
        if tx.len() > wire::MAX_TX || out.len() + 4 + tx.len() > MAX_BLOCK {
            return Err("block size".into());
        }
        out.extend((tx.len() as u32).to_le_bytes());
        out.extend(*tx);
    }
    Ok(out)
}

pub(super) struct Delta {
    pub(super) id: [u8; 32],
    outputs: Vec<(Outpoint, Record)>,
    spent: BTreeSet<[u8; 32]>,
    targets: BTreeSet<[u8; 32]>,
}

impl Delta {
    pub(super) fn verify(parent: &Parent, raw: &[u8]) -> Result<Self, String> {
        if parent.height >= 17_280 || raw.len() > MAX_BLOCK {
            return Err("outside fixture epoch or block bound".into());
        }
        let mut rest = raw.strip_prefix(&parent.id[..]).ok_or("wrong parent")?;
        rest = rest
            .strip_prefix(&parent.height.to_le_bytes()[..])
            .ok_or("wrong height")?;
        let (count, mut rest) = rest.split_at_checked(2).ok_or("missing count")?;
        let mut delta = Self {
            id: hash(&[BLOCK_DOMAIN, raw]),
            outputs: Vec::new(),
            spent: BTreeSet::new(),
            targets: BTreeSet::new(),
        };
        let (mut gates, mut constraints, mut members) = (0usize, 0usize, 0usize);
        for _ in 0..u16::from_le_bytes(count.try_into().unwrap()) {
            let (size, remaining) = rest
                .split_at_checked(4)
                .ok_or("missing transaction length")?;
            let size = u32::from_le_bytes(size.try_into().unwrap()) as usize;
            let (tx, tail) = remaining
                .split_at_checked(size)
                .ok_or("truncated transaction")?;
            let (body, metrics) = checked_body(parent, tx)?;
            gates += metrics.multipliers;
            constraints += metrics.constraints;
            members += RING_SIZE * body.inputs.len();
            if gates > 1_048_576 || constraints > 4_194_304 || members > 5_120 {
                return Err("block proof limits".into());
            }
            for input in body.inputs {
                if !delta.spent.insert(input.image) {
                    return Err("repeated spend in block".into());
                }
            }
            let txid = transaction_id(tx);
            for (index, output) in body.outputs.into_iter().enumerate() {
                let id = (txid, index as u32);
                if parent.coins.contains_key(&id)
                    || !delta
                        .targets
                        .insert(*output.ring_member().target_key.as_bytes())
                {
                    return Err("repeated outpoint or target".into());
                }
                delta.outputs.push((
                    id,
                    Record {
                        output,
                        created: parent.height,
                    },
                ));
            }
            rest = tail;
        }
        if !rest.is_empty() {
            return Err("block trailing bytes".into());
        }
        Ok(delta)
    }

    pub(super) fn apply(self, parent: &mut Parent) {
        parent.coins.extend(self.outputs);
        parent.spent.extend(self.spent);
        parent.targets.extend(self.targets);
        parent.id = self.id;
        parent.height += 1;
    }
}
