# Testnet relaunch — 2026-12-23

The public testnet was stopped and relaunched from genesis on protocol `10.0.0`, with the owner's approval. The old protocol 8 chain, last at height 202, was archived. Balances on it do not carry over. Anyone running a protocol 8 node must update and start with an empty ledger.

## Deployed build

| Item | Value |
|---|---|
| Source | `fefae12f89f095f66c6b9b3c3f9a6a693b7105b1` (merged main) |
| Crate / protocol | `0.6.0` / `10.0.0` |
| Target | `aarch64-unknown-linux-gnu`, release, default features |
| Build | [Release workflow 51253873890](https://github.com/botho-project/botho/actions/runs/51253873890), `dry_run=true`; nothing was published |
| Node binary SHA-256 | `9556dd1639e441c94a4b629a773b40f1341bd658c746794c0637efa7312e9864` |
| Genesis | `9ba39a7a724c…`, unchanged from earlier testnets |

The ARM64 package passed the workflow's runtime check, which starts the binaries, restores a testnet ledger and builds the mainnet genesis. The reproducibility check also passed. The Windows runtime check failed because the hosted runner had no `unzip`.

## Earlier the same day: protocol 8 hotfix

The nodes were running `bc742555` (protocol `8.0.0`). At about 04:50–04:54 UTC they were updated one at a time, EU first, to `504da425` from the `hotfix/protocol8-sync` branch. It added two sync fixes: [#2135](https://github.com/botho-project/botho/pull/2135), for a node crash caused by an extreme advertised height, and [#2137](https://github.com/botho-project/botho/pull/2137). Each node was healthy at its first check, 5 seconds after starting, at the same height and tip. The relaunch replaced this build an hour later.

## Relaunch

The five hosts are `seed.botho.io`, `seed2.botho.io`, `faucet.botho.io`, `eu.seed.botho.io` and `ap.seed.botho.io`. Each runs `botho.service`.

1. Copied the binary to all five hosts and checked its SHA-256 on each before stopping anything.
2. Stopped all five nodes, starting at 05:48:30 UTC. On each host, archived `~/.botho/testnet`, checked the archived ledger and node key against the originals, moved the old `ledger/` aside and installed the new binary.
3. Started the faucet, then `seed`, `seed2`, EU and AP. The last start finished by 05:48:54 UTC.
4. Kept every `config.toml` and `node_key`, so peer identities, the faucet wallet and the DNS seed records did not change.

Old-protocol nodes were not firewalled, and none of them prevented the new chain from starting.

## Result

- All five nodes reported `fefae12` and the same genesis, each with three or four peers.
- The first block took more than a minute, while the miner prepared. Every node logged one stall warning for slot 1 and then recovered. Idle blocks then arrived about 40 seconds apart on average, with gaps from 8 to 63 seconds.
- At height 34 the faucet paid 1 BTH to a new command-line wallet. Transaction `292b69a4c6b15f1d989b6853ca612d23d0c01365fcd3ef02a281aab2a8612866` was confirmed, and the wallet showed the 1 BTH balance at height 38.
- At height 38 all five nodes had the same tip.

**Not tested:** a payment from the web wallet, the Snap or the mobile app, or a spend from the command-line wallet. The website's code already asks the node for protocol 10 fees.

**Problem found:** the command-line wallet cannot find the public nodes by itself, because its built-in addresses are wrong. This check used an SSH tunnel to the EU node. The bug predates the relaunch and was fixed later that day in [#2144](https://github.com/botho-project/botho/pull/2144).

## Temporary faucet setting

The faucet is the only miner, and it stops when it holds more than 10,000 BTH and nothing is pending. That would have stopped the chain at about block 200, before most received coins could be spent ([#2145](https://github.com/botho-project/botho/issues/2145)). At height 90 the faucet was restarted with `--testnet-mint-until 1798300196`, which keeps it mining until 2026-12-26 15:49:56 UTC. The setting is in `/etc/systemd/system/botho.service.d/50-mint-window-20261223.conf` on `faucet.botho.io`. The node refuses to start with an expired deadline, so to restart the service after that time, first remove that file and run `systemctl daemon-reload`.

## Backups and rollback

Each host keeps root-only backups. They contain node keys, and the faucet's also contains its wallet phrase, so they must stay on their hosts.

| Directory | Contents |
|---|---|
| `/var/backups/botho-relaunch-20261223` | Final protocol 8 binary (`504da425`), its ledger and a full `testnet.tar.gz` |
| `/var/backups/botho-hotfix-20261223` | November binary (`bc742555`), its unit file and `testnet.tar.gz` |

To return to the protocol 8 chain, stop all five nodes, move the new `ledger/` aside, then restore the `504da425` binary and its ledger from `/var/backups/botho-relaunch-20261223` on every host before starting any of them. Protocol 8 and protocol 10 nodes cannot share a network. Going back would abandon the new chain, so it needs its own decision.
