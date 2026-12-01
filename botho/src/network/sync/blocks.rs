// Copyright (c) 2024 Botho Foundation

use super::{SyncResponse, BLOCKS_PER_REQUEST, MAX_RESPONSE_SIZE};
use crate::{block::Block, ledger::Ledger};

impl SyncResponse {
    pub(crate) fn blocks_from_ledger(ledger: &Ledger, start: u64, count: u32) -> Self {
        bounded_blocks(start, count, MAX_RESPONSE_SIZE, |height| {
            ledger.get_block(height).ok()
        })
    }
}

fn bounded_blocks(
    start: u64,
    count: u32,
    limit: u64,
    mut read: impl FnMut(u64) -> Option<Block>,
) -> SyncResponse {
    let mut blocks = Vec::new();
    let count = count.min(BLOCKS_PER_REQUEST) as usize;
    // SyncCodec uses bincode's fixed-width encoding. The enum tag, Vec
    // length and has_more flag occupy the same space for every Blocks reply.
    let mut bytes = bincode::serialized_size(&SyncResponse::Blocks {
        blocks: Vec::new(),
        has_more: false,
    })
    .expect("fixed-width sync response envelope");
    for height in (start..=u64::MAX).take(count) {
        let Some(block) = read(height) else { break };
        let size = match bincode::serialized_size(&block) {
            Ok(size) => size,
            Err(err) => {
                tracing::warn!(height, %err, "Could not encode a historical block");
                return SyncResponse::Error(format!("Could not encode block at height {height}"));
            }
        };
        bytes = bytes.saturating_add(size);
        if bytes >= limit {
            return if blocks.is_empty() {
                SyncResponse::Error(format!(
                    "Block at height {height} does not fit in a single sync/1 response"
                ))
            } else {
                SyncResponse::Blocks {
                    blocks,
                    has_more: true,
                }
            };
        }
        blocks.push(block);
    }
    let has_more = !blocks.is_empty()
        && blocks.len() == count
        && start.checked_add(blocks.len() as u64).is_some();
    SyncResponse::Blocks { blocks, has_more }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_the_codec_boundary_and_resumes_at_the_next_height() {
        let block = Block::genesis();
        let pair = SyncResponse::Blocks {
            blocks: vec![block.clone(); 2],
            has_more: true,
        };
        let limit = bincode::serialize(&pair).unwrap().len() as u64;
        let read = |h| (h <= 42).then(|| block.clone());
        for (start, expected_more) in [(41, true), (42, false)] {
            let reply = bounded_blocks(start, 2, limit, read);
            assert!((bincode::serialize(&reply).unwrap().len() as u64) < limit);
            assert!(
                matches!(reply, SyncResponse::Blocks { blocks, has_more } if blocks.len() == 1 && has_more == expected_more)
            );
        }
        assert!(
            matches!(bounded_blocks(41, 2, limit + 1, read), SyncResponse::Blocks { blocks, .. } if blocks.len() == 2)
        );
        let single = bincode::serialized_size(&SyncResponse::Blocks {
            blocks: vec![block.clone()],
            has_more: false,
        })
        .unwrap();
        assert!(
            matches!(bounded_blocks(41, 2, single, read), SyncResponse::Error(msg) if msg.contains("height 41"))
        );
    }

    #[test]
    fn caps_reads_by_requested_count_and_representable_height() {
        let read = |_| Some(Block::genesis());
        assert!(
            matches!(bounded_blocks(0, 0, MAX_RESPONSE_SIZE, |_| panic!("zero count read")), SyncResponse::Blocks { blocks, has_more: false } if blocks.is_empty())
        );
        assert!(
            matches!(bounded_blocks(u64::MAX, 2, MAX_RESPONSE_SIZE, read), SyncResponse::Blocks { blocks, has_more: false } if blocks.len() == 1)
        );
        assert!(
            matches!(bounded_blocks(1, BLOCKS_PER_REQUEST + 1, MAX_RESPONSE_SIZE, read), SyncResponse::Blocks { blocks, has_more: true } if blocks.len() == BLOCKS_PER_REQUEST as usize)
        );
    }
}
