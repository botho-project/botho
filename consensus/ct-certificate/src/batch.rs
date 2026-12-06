//! Decode the complete stored transfer batch committed by a certified header.
use crate::Hash;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};

pub const MAX_TX: usize = 102400;
pub const MAX_BATCH_BYTES: usize = 40 * 1024 * 1024;

pub fn combined_root(native: Hash, ct: Hash) -> Hash {
    let mut h = Sha256::new();
    h.update(b"Botho confidential candidate body v1\0");
    h.update(native);
    h.update(ct);
    h.finalize().into()
}
pub fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, b) = input
        .split_at_checked(n)
        .context("truncated confidential block")?;
    *input = b;
    Ok(a)
}
pub fn uint(input: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into()?) as usize)
}
pub fn blob<'a>(input: &mut &'a [u8], max: usize) -> Result<&'a [u8]> {
    let size = uint(input)?;
    ensure!(size <= max, "confidential block field exceeds bound");
    take(input, size)
}
pub fn receipt_offsets(stored: &[u8]) -> Result<Vec<usize>> {
    let mut body = stored;
    let count = uint(&mut body)?;
    ensure!(count <= 256, "invalid stored transfer count");
    let mut offsets = Vec::with_capacity(count);
    for _ in 0..count {
        offsets.push(stored.len() - body.len());
        blob(&mut body, MAX_TX)?;
        let outputs = uint(&mut body)?;
        ensure!((1..=16).contains(&outputs), "invalid stored output count");
        for _ in 0..outputs {
            blob(&mut body, MAX_TX)?;
        }
    }
    ensure!(body.is_empty(), "trailing stored batch data");
    Ok(offsets)
}

pub fn batch_contains(
    stored: &[u8],
    id: Hash,
    transaction_id: impl Fn(&[u8]) -> Hash,
) -> Result<bool> {
    for offset in receipt_offsets(stored)? {
        if transaction_id(blob(&mut &stored[offset..], MAX_TX)?) == id {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn contains_certified(
    tx_root: Hash,
    native_root: Hash,
    batch_bytes: usize,
    batch: &[u8],
    id: Hash,
    transaction_id: impl Fn(&[u8]) -> Hash,
) -> Result<bool> {
    ensure!(
        (4..=MAX_BATCH_BYTES).contains(&batch_bytes)
            && batch.len() == batch_bytes
            && combined_root(native_root, Sha256::digest(batch).into()) == tx_root,
        "transfer batch differs from certified body"
    );
    batch_contains(batch, id, transaction_id)
}
