## Privacy Features

A Botho wallet gives you an address you can share. Each payment to that address creates a different one-time destination on the ledger. The ledger also records the output amount, fee and block containing the payment. Someone who knows an invoice amount and when it was paid may be able to associate that payment with you.

### Receiving a payment

Suppose two people send to the address on your donation page. Each sender's wallet creates a fresh one-time key using your public address, a classical Diffie–Hellman exchange and an ML-KEM-768 shared secret. Each output carries its own key and ML-KEM ciphertext.

To find those payments, your wallet uses its private view key and its ML-KEM secret key. It can then recognize both outputs as yours. Spending also requires the private spend key. Anyone holding your recovery phrase can restore these keys.

### Spending and ring signatures

For each input, the wallet signs with CLSAG using a ring of 20 candidate outputs by default. The signature proves the spender controls one member of the ring. Public input and output amounts can help an observer rule out decoys, so the ring size alone tells you little about how many candidates remain plausible.

On the current testnet, ordinary payments and block rewards have public amounts. Confidential amounts using Pedersen commitments and range proofs are in development under ADR 0006. Optional encrypted memos use the classical shared secret. [Botho's cryptography review scope](https://github.com/botho-project/botho/blob/8b7ea8be/docs/security/external-audit-scope.md)

### Long-term recipient privacy

The purpose of ML-KEM-768 is to make it harder to link a recorded output to its recipient if quantum computers can one day defeat classical key exchange. Someone can keep the ciphertext from today's payment and analyze it years later. Changing the protocol for future payments cannot remove those earlier records. Botho currently uses classical CLSAG signatures to authorize spending. [Why Botho is retaining ML-KEM-768](/announcements/ml-kem-768)

### Using a wallet

- Keep a receipt or invoice private when its amount and date could identify a payment.
- Use separate receiving addresses for activities you want to keep separate. Publishing the same address on two websites connects those activities outside the ledger.
- A remote node can see connection metadata such as your IP address. Running your own node lets your wallet query a node you control.
