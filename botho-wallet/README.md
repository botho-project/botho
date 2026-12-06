## botho-wallet

A standalone thin wallet client for Botho. It manages its own keys locally and
communicates with untrusted Botho nodes over JSON-RPC — private keys never leave
the wallet.

### Receiving and sending

`botho-wallet init` creates a mainnet wallet. Use `botho-wallet init --testnet`
for test BTH. With the default build, copy the full address printed by
`botho-wallet address` into `botho-wallet send <address> <amount>`.
The recipient prefix must match the wallet's network. When the wallet
connects to a node, it checks the reported network and the hash of block zero.
`address --pq` also displays the raw public keys.

After submitting a payment, use `botho-wallet status <transaction-hash>`
with the same wallet to check for confirmation. A pending payment is in the
responding node's queue. An unknown result means that node has no record of
the hash. Confirm receipt with the recipient before making another payment.
If the fee changes while the approval prompt is open and the approved amount
falls below the current wallet fee, `send` stops so you can review a new quote.
Use `--max-fee <BTH>` to set the most you will pay for this transaction. The
wallet checks the signed fee before submission, including with `--yes`. A fee
exactly at the limit is allowed.

A build without the `pq` feature can export a recovery phrase and display
its classical key fingerprint. Protocol 6 and later require the default
build for payments.

Older CLI versions recorded mainnet in every wallet file. To use such a wallet
on testnet, recover the same phrase into a separate wallet directory with
`botho-wallet --wallet /path/to/testnet/wallet.dat init --recover --testnet`.

### Key modules (`src/`)

- `keys` — key management.
- `storage` — encrypted local wallet storage.
- `secmem` — secure (zeroizing) in-memory secret handling.
- `transaction`, `transaction_legacy` — transaction construction.
- `ring_builder`, `decoy_selection` — ring-signature assembly and decoy choice.
- `fee_estimation` — fee estimation.
- `discovery`, `rpc_pool` — node discovery and pooled JSON-RPC connections to
  untrusted nodes.
- `commands` — CLI subcommands (`main.rs` is the entry point).

### Recovering customer deposits

After mnemonic recovery, `balance`, `sync`, and `send` scan customer subaddresses
0 through 10,000 inclusive, along with the reserved change address. If you
assign a different range in the exchange scanner, save the same bounds beside
the wallet. For a wallet named `wallet.dat`, the file is
`wallet.dat.subaddresses.json` and its contents look like this:

```json
{"subaddress_min": 10001, "subaddress_max": 20000}
```

Keep a copy of custom bounds with the wallet backup. The default address and
reserved change address are always included. `export-scanner` includes custom
bounds in its configuration. The opt-in commands `ct1-history` and `ct1-send`
use the same range after recovery. Pass `--subaddress INDEX` to either command
to include an additional address for that invocation.

The standalone wallet also scans these indices for deposits sent to addresses
created by earlier versions of the Rust `pq_public_address()` and
`QuantumSafeAccountKey::from_mnemonic()` helpers. Restore the original wallet
phrase and use `sync` to recover them. New addresses from the Rust helpers and
the CLI use the same key derivation. To monitor payments to both families,
run the regular exchange scanner and a second one using the configuration
from `export-scanner --historical-pq`. Each has its own checkpoint.
[Exchange scanner instructions](../botho-exchange-scanner/README.md#scan-hybrid-deposits)

### Workspace fit

A client-facing binary crate. It talks to a `botho` node's RPC interface rather
than embedding node logic, and reuses the workspace's transaction and crypto
crates for constructing spends.

### Pay from a confidential committee wallet

Build the standalone CLI with `--features ct1-wallet` for an explicitly
configured CT1 committee. The regular encrypted wallet supplies the private
keys. The wallet scans public blocks from genesis to a pinned tip through its
configured committee validator. It recovers owned rewards and confidential outputs,
applies public spend markers, and selects mature inputs from one domestic
origin epoch. Each input needs nineteen distinct decoys in the CLI's randomly
placed age window. The wallet reserves every real input and decoy for just
one ring in that payment. The wallet prices candidate sets locally and reuses the
selected rings through approval and expiry retries.

```sh
botho-wallet --wallet payer.wallet ct1-send "$recipient" 1.250000000001 \
  --rpc 127.0.0.1:17110 --committee committee.json
```

To verify settlement locally, obtain the committee file independently and pass
`--committee committee.json` to `ct1-send`. The wallet checks that the funding
context names that committee before signing. For a terminal decision it verifies
the quorum signatures on the child of the reviewed parent, downloads the complete
confidential batch and checks its commitment before looking up the payment.
Funding discovery still relies on the configured validator. After an interruption,
use the same committee file with a validator or receipt archive.

```sh
botho-wallet --wallet payer.wallet ct1-status --rpc 127.0.0.1:17110 --committee committee.json
```

For a remote validator, pass the HTTPS URL of an operator you trust to
serve the complete ledger and report its certified blocks accurately.
The wallet checks the server name and certificate chain. By default it
uses the bundled public roots. For a private CA, obtain its PEM file
from the operator through a trusted channel and pass it with the URL.

```sh
botho-wallet --wallet payer.wallet ct1-send "$recipient" 1.250000000001 \
  --rpc https://validator.example/ct1 --rpc-ca validator-ca.pem
```

The CA file supplies the entire trust store for that endpoint. The wallet
contacts the specified URL directly and stops on redirects. The operator
can see the client's network address, the public funding rings and the
signed payment. Keys and output openings stay in the wallet. The CLI relies
on the operator for inclusion and expiry decisions.

The validator keeps its committee RPC on loopback. For an nginx deployment,
bind the validator with `--ct-rpc 127.0.0.1:17110` and include the
[wallet location](../infra/seed/ct1-wallet-location.conf) inside its HTTPS
server block. The location accepts wallet POSTs at `/ct1` and forwards
them to the committee listener. Use a certificate covering the configured
hostname.

An operator can supply explicit rings with `--rings funding.json`. Each array
element has a `spend` object and a `ring` array containing twenty outpoints.
Each outpoint has a hexadecimal 32-byte `id` and a numeric `index`. Keep
that file private. The CLI checks that these rings are disjoint as well. The wallet requests the sorted union of the chosen rings
when binding the proof to the current parent. Automatic discovery requires
complete block history on the selected validator.

The CLI checks the network genesis, prepares the recipient and change outputs,
then displays the parent, exact amount, fee and change. It generates and verifies
the local proof while the customer reviews those terms. An optional
`--max-fee <BTH>` applies to the initial payment and every repriced attempt.
With a pinned committee, one approval covers the displayed amount, fee and change
through the displayed last spend height (twenty blocks after the reviewed parent).
The wallet keeps the recipient, inputs and rings fixed. Each replacement needs a
new proof for its exact parent and a chain of committee-signed blocks back to the
reviewed parent. After a submission, the wallet verifies exclusion from the
certified batch before preparing a replacement. A change in price or expiry of
the approval stops the send. Closing the CLI ends the approval.
Without a committee file, the wallet asks again after a parent change.
Before submission the wallet saves the transaction ID, committee identifier and
reviewed parent in a private directory alongside the wallet file. An interrupted
payment remains unresolved until its committee certifies the reviewed block.
Use the same wallet path to read the saved receipt or query a trusted
validator from that committee.

```sh
botho-wallet --wallet payer.wallet ct1-status
botho-wallet --wallet payer.wallet ct1-status --rpc https://validator.example/ct1 --rpc-ca validator-ca.pem
```

The status command can run with the wallet locked. Its only network request
reads the inclusion decision. A confirmed or expired decision is saved locally.
An unresolved receipt blocks further confidential sends from that wallet file.
Use `--tx <transaction-id>` to read an older saved receipt. Keep the adjacent
`payer.wallet.ct1` directory with wallet backups and when moving the wallet
file. A recovery phrase alone cannot reconstruct an interrupted submission's
committee and reviewed parent. Older CLI releases did not create this journal.
