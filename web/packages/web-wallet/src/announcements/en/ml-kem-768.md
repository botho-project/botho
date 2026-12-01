## What did Anthropic find?

On November 30, Anthropic published a quantum algorithm for some of the lattice problems behind ML-KEM. Its advantage emerges as one mathematical parameter grows very large. The three standardized ML-KEM variants all keep that parameter fixed. The independent Cryptography Incident Review Group found that, at the sizes used today, this method would take vastly more computation than earlier attacks, which are already beyond practical reach. [Anthropic’s paper](https://github.com/anthropics/formal-math/blob/487d55985d80f85f6b749248c513ec43eae38336/lattices/papers/01-quasi-polynomial-quantum-algorithms.pdf) · [Independent assessment](https://cirg.org/statements/1/)

## Where does Botho use it?

When someone pays you, their wallet uses the ML-KEM public key in your address to create a shared secret. It combines that secret with a second one from classical elliptic-curve cryptography to create a one-time destination for the payment. Your wallet uses both secrets to recognize the money as yours. Spending uses a separate mechanism, a classical ring signature. Payment amounts are currently public.

## What would change our decision?

A payment recorded today can be studied years from now. A future wallet upgrade could protect new payments, while old records would still be available to analyze. That is why we’ve included historical recipient privacy and wallet recovery in the scope proposed for independent review.

We’ll revisit ML-KEM-768 if independent researchers show a materially cheaper attack at the exact parameters Botho uses, demonstrate a way to identify recipients at those parameters, or NIST changes its guidance. Any replacement needs a way for people restoring a wallet from its seed phrase to find and spend payments received before the switch. [Botho’s technical assessment](https://github.com/botho-project/botho/blob/ba48575619ef360e22a0b034101dc0f8753c99a3/docs/security/ml-kem-768-risk-2026-12-01.md)
