use super::*;
const WIRE: &[u8] = b"Botho confidential candidate block v1\0";

#[derive(Clone)]
pub struct CandidateBlock {
    pub native: Block,
    pub transfers: Vec<Vec<u8>>,
}

pub(super) fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, b) = input
        .split_at_checked(n)
        .context("truncated confidential block")?;
    *input = b;
    Ok(a)
}
pub(super) fn uint(input: &mut &[u8]) -> Result<usize> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into()?) as usize)
}
pub(super) fn blob<'a>(input: &mut &'a [u8], max: usize) -> Result<&'a [u8]> {
    let size = uint(input)?;
    ensure!(size <= max, "confidential block field exceeds bound");
    take(input, size)
}
pub(super) fn append_blob(buf: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    buf.extend(u32::try_from(bytes.len())?.to_le_bytes());
    buf.extend(bytes);
    Ok(())
}
impl CandidateBlock {
    pub fn encode(&self) -> Result<Vec<u8>> {
        ensure!(
            self.transfers.len() <= 256,
            "confidential block transfer count"
        );
        let size = usize::try_from(bincode::serialized_size(&self.native)?)?;
        ensure!(size <= MAX_NATIVE_BLOCK, "native block size");
        let mut b = WIRE.to_vec();
        append_blob(&mut b, &bincode::serialize(&self.native)?)?;
        b.extend((self.transfers.len() as u32).to_le_bytes());
        for tx in &self.transfers {
            ensure!(
                tx.len() <= MAX_TX && b.len() + 4 + tx.len() <= MAX_BLOCK,
                "confidential block size"
            );
            append_blob(&mut b, tx)?;
        }
        ensure!(b.len() <= MAX_BLOCK, "confidential block size");
        Ok(b)
    }
    pub fn decode(raw: &[u8]) -> Result<Self> {
        use bincode::Options;
        ensure!(raw.len() <= MAX_BLOCK, "confidential block size");
        let mut b = raw
            .strip_prefix(WIRE)
            .context("unknown confidential block format")?;
        let native = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_BLOCK as u64)
            .reject_trailing_bytes()
            .deserialize(blob(&mut b, MAX_NATIVE_BLOCK)?)?;
        let n = uint(&mut b)?;
        ensure!(n <= 256, "confidential block transfer count");
        let mut transfers = Vec::with_capacity(n);
        for _ in 0..n {
            transfers.push(blob(&mut b, MAX_TX)?.to_vec());
        }
        ensure!(b.is_empty(), "trailing confidential block bytes");
        Ok(Self { native, transfers })
    }
}
