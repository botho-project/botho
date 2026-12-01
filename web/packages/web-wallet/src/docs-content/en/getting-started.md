## Getting Started with Botho

Botho is a privacy-focused cryptocurrency currently available on testnet. Wallets create a one-time destination for each payment. Validators use the Stellar Consensus Protocol (SCP) to agree on blocks. The time it takes a payment to confirm varies with network activity and validator availability.

### What Makes Botho Different?

On the testnet you can see the amount of a payment and the block that recorded it. Several parts of the protocol determine what else the ledger reveals.

- **Stealth addresses** let a sender create a different destination for each payment to your public address. Your wallet recognizes those outputs with its private keys.
- **ML-KEM-768** contributes a shared secret to that destination alongside a classical key exchange. The ciphertext stays on the ledger and can be studied in the future. [Recipient privacy on Botho](/docs#privacy)
- **Federated Byzantine Agreement** provides fast finality — consensus safety never depends on hashpower
- **Egalitarian issuance** distributes new coins through RandomX CPU mining that is deliberately decoupled from consensus: mining earns rewards but buys no say over which transactions confirm
- **Progressive fees** use a cluster factor from 1× to 6× based on coin provenance. The protocol directs 80% of each block’s transaction fees to the lottery pool and burns the remainder. Researchers are still measuring how this affects wealth concentration.

### Creating a Wallet

Getting started with Botho takes just a few steps:

1. **Visit the Wallet page** - Click "Launch Wallet" from the homepage or navigate directly to the wallet
2. **Choose "Create New Wallet"** - You can also import an existing wallet if you have a recovery phrase
3. **Secure your recovery phrase** - You'll be shown a 24-word mnemonic phrase. Write this down on paper and store it in a safe place. This phrase is the **only way** to recover your funds if you lose access to your device
4. **Optional: Set a password** - Add an encryption password for additional security. You'll need this password each time you open the wallet in this browser

**Important:** Never share your recovery phrase with anyone. Anyone with these words can access your funds. Never store it digitally (no screenshots, no cloud storage, no password managers).

### Understanding Your Wallet Address

Use **Receive** in your wallet to copy the complete address. A testnet address starts with `tbotho://2/`. The corresponding mainnet prefix is `botho://2/`. The v2 format includes the classical view and spend public keys and two post-quantum public keys, so it is several thousand characters long.

Share the address with your sender. The wallet uses the public keys in the address to create a fresh destination for each payment. The recovery phrase and private keys stay with you.

### Receiving Your First Payment

When someone sends you BTH:

1. They use your public address to derive a unique one-time address
2. The transaction is broadcast to the network and included in a block
3. Your wallet scans new blocks and detects payments addressed to you
4. The funds appear in your balance, usually within one block — block time adapts to network load, from 3 seconds under very heavy traffic up to 40 seconds when the network is idle

### Sending Payments

To send BTH to someone else:

1. Click the **Send** button in your wallet
2. Enter the recipient's Botho address
3. Enter the amount to send
4. Review the transaction details including the fee
5. Confirm the transaction

Transactions are final once confirmed—there are no chargebacks or reversals in Botho.

### Transaction Fees

The wallet displays the fee when you review a transfer. The minimum depends on transaction size, the number of outputs and memos, and coin provenance. An additional charge can depend on value and holding time. Relays can raise their minimum under congestion.

The protocol directs 80% of each block’s transaction fees to the lottery pool and burns the remainder. A per-block payout cap allows part of the pool to carry over to later draws.

### Security Best Practices

- **Back up your recovery phrase** on paper, stored in a secure location
- **Use a password** to encrypt your wallet in the browser
- **Consider running your own node** for maximum privacy
- **Verify addresses carefully** before sending funds—transactions cannot be reversed
