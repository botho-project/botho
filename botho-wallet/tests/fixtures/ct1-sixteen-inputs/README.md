# Certified sixteen-input wallet payment

Five loopback validators running Botho `92d334d0bf30e84e3f68d453ab076e11aa8f6077` settled this transaction at height 17,087. The private rehearsal used the mainnet genesis and opt-in CT1 binaries. The public test phrases in `ct1_settlement.rs` own the source rewards and the receiving account.

| File | Source |
| --- | --- |
| `committee.json` | The five public validator identities, four-signature threshold, and checkpoint used during the run |
| `decision.json` | The finalized result of `wallet_getDecisionProof` for parent height 17,086 |
| `batch.bin` | Complete bytes from `wallet_getDecisionPage` for the certified block |
| `rewards.csv` | The 320 native ring members returned by `wallet_getFundingContext` in their original order. Each block's first reward was 50 BTH. |

The signed payment spent sixteen 50 BTH rewards. The receiver opened 774.000000000001 BTH, and the sender opened 18.701465116671 BTH in change. The fee was 7.298534883328 BTH. The offline test checks the committee certificate, batch inclusion, transaction proof, input key images, and both openings. It uses the captured ring members as its funding context.

Run it from the repository root with `cargo test --locked -p botho-wallet --features ct1-wallet --test ct1_settlement`.
