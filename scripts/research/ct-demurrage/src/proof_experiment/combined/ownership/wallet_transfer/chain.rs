//! Inactive, first-epoch transfer replay. The LMDB journal and its block
//! identifiers belong only to this experiment. Each signed block is the
//! source for both its new outputs and spent key images.
use super::{block::*, *};
use heed::{
    byteorder::BigEndian,
    types::{Bytes, U64},
    Database, Env, EnvOpenOptions, RwTxn,
};
use std::path::Path;
#[cfg(feature = "standalone-wallet")]
mod restored_wallet;
mod slots;
mod trials;

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;
struct Journal {
    env: Env,
    meta: Database<Bytes, Bytes>,
    blocks: Database<U64<BigEndian>, Bytes>,
}

impl Journal {
    fn open(dir: &Path) -> Fallible<Self> {
        // Only open private test directories. The fixture never writes an
        // LMDB file outside heed while that environment is open.
        let env = unsafe {
            EnvOpenOptions::new()
                .max_dbs(2)
                .map_size(64 << 20)
                .open(dir)?
        };
        let mut txn = env.write_txn()?;
        let meta = env.create_database(&mut txn, Some("ct1-research-meta"))?;
        let blocks = env.create_database(&mut txn, Some("ct1-research-blocks"))?;
        txn.commit()?;
        Ok(Self { env, meta, blocks })
    }

    fn initialize(&self, snapshot: &[u8]) -> Fallible<Parent> {
        let parent = Parent::from_snapshot(snapshot, HEIGHT)?;
        let mut txn = self.env.write_txn()?;
        if !self.meta.is_empty(&txn)? || !self.blocks.is_empty(&txn)? {
            return Err("journal already initialized".into());
        }
        self.meta.put(&mut txn, b"funding", snapshot)?;
        self.meta.put(&mut txn, b"tip", &parent.id)?;
        txn.commit()?;
        Ok(parent)
    }

    fn restore(&self, funding_root: &[u8; 32]) -> Fallible<Parent> {
        let txn = self.env.read_txn()?;
        let funding = self.meta.get(&txn, b"funding")?.ok_or("missing funding")?;
        let mut parent = Parent::from_snapshot(funding, HEIGHT)?;
        if &parent.id != funding_root {
            return Err("funding root mismatch".into());
        }
        for row in self.blocks.iter(&txn)? {
            let (height, bytes) = row?;
            if parent.height != height {
                return Err("block journal gap".into());
            }
            Delta::verify(&parent, bytes)?.apply(&mut parent);
        }
        if self.meta.get(&txn, b"tip")? != Some(&parent.id[..]) {
            return Err("replay differs from committed tip".into());
        }
        Ok(parent)
    }

    fn stage(
        &self,
        txn: &mut RwTxn<'_>,
        parent: &Parent,
        bytes: &[u8],
        next: &Delta,
    ) -> Fallible<()> {
        if self.meta.get(txn, b"tip")? != Some(&parent.id[..])
            || self.blocks.get(txn, &parent.height)?.is_some()
        {
            return Err("head changed before commit".into());
        }
        self.blocks.put(txn, &parent.height, bytes)?;
        self.meta.put(txn, b"tip", &next.id)?;
        Ok(())
    }

    fn append(&self, parent: &mut Parent, transfers: &[&[u8]]) -> Fallible<()> {
        let bytes = block_bytes(parent, transfers)?;
        let next = Delta::verify(parent, &bytes)?;
        let mut txn = self.env.write_txn()?;
        self.stage(&mut txn, parent, &bytes, &next)?;
        txn.commit()?;
        next.apply(parent);
        Ok(())
    }

    fn disconnect(&self, expected_tip: &[u8; 32]) -> Fallible<()> {
        let mut txn = self.env.write_txn()?;
        let (height, last) = self.blocks.last(&txn)?.ok_or("no block to disconnect")?;
        if self.meta.get(&txn, b"tip")? != Some(&expected_tip[..])
            || &hash(&[BLOCK_DOMAIN, last]) != expected_tip
        {
            return Err("rollback tip mismatch".into());
        }
        let previous: [u8; 32] = last.get(..32).ok_or("missing parent")?.try_into()?;
        self.blocks.delete(&mut txn, &height)?;
        self.meta.put(&mut txn, b"tip", &previous)?;
        txn.commit()?;
        Ok(())
    }
}
