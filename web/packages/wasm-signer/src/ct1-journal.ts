import type { Ct1PaymentAuthorization, Ct1PreparedPayment, WasmSigner } from './index'

export interface Ct1AttemptReceipt {
  network: 'botho-mainnet' | 'botho-testnet'
  /** Default spend public key, used only to partition local storage. */
  wallet: string
  committee: string
  parent: string
  parentHeight: string
  txHash: string
}

export type Ct1JournalEntry =
  | { status: 'pending'; receipt: Ct1AttemptReceipt; wire: Uint8Array; committeeJson: string }
  | { status: 'confirmed' | 'excluded'; receipt: Ct1AttemptReceipt; committeeJson: string }

type Verifier = NonNullable<WasmSigner['verifySavedCt1Attempt']>

const databaseName = 'botho-ct1-payments'
const table = 'latest'
const hash = /^[0-9a-f]{64}$/

function readEntry(value: unknown, network: string, wallet: string): Ct1JournalEntry | undefined {
  if (value === undefined) return undefined
  const entry = value as Ct1JournalEntry
  const r = entry?.receipt
  if (!r || r.network !== network || r.wallet !== wallet || !hash.test(r.txHash)
    || !hash.test(r.parent) || !hash.test(r.committee) || !/^\d{1,20}$/.test(r.parentHeight)
    || typeof entry.committeeJson !== 'string' || entry.committeeJson.length > 65536
    || !(entry.status === 'confirmed' || entry.status === 'excluded' ||
      (entry.status === 'pending' && entry.wire instanceof Uint8Array && entry.wire.length > 0))) {
    throw new Error('Invalid local confidential payment record')
  }
  return entry
}

/** Latest attempt for one wallet across tabs and browser restarts. Only a
 * committed attempt may be handed to the relay. A terminal receipt stays
 * visible until the customer authorizes another payment. */
export class Ct1BrowserJournal {
  private readonly db: IDBDatabase
  private readonly network: Ct1AttemptReceipt['network']
  private readonly wallet: string

  private constructor(db: IDBDatabase, network: Ct1AttemptReceipt['network'], wallet: string) {
    this.db = db
    this.network = network
    this.wallet = wallet
  }

  /** Avoid opening an empty database on ordinary wallet dashboards. Older
   * browsers can still read the store through open(). */
  static async exists(): Promise<boolean> {
    return !indexedDB.databases || (await indexedDB.databases()).some(db => db.name === databaseName)
  }

  static async open(network: Ct1AttemptReceipt['network'], wallet: string): Promise<Ct1BrowserJournal> {
    if (!hash.test(wallet)) throw new Error('Expected the default wallet spend public key in lowercase hex')
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const opening = indexedDB.open(databaseName, 1)
      opening.onupgradeneeded = () => opening.result.createObjectStore(table)
      opening.onerror = () => reject(opening.error)
      opening.onsuccess = () => resolve(opening.result)
    })
    db.onversionchange = () => db.close()
    return new Ct1BrowserJournal(db, network, wallet)
  }

  close(): void { this.db.close() }

  private transaction<T>(mode: IDBTransactionMode,
    act: (entry: Ct1JournalEntry | undefined, save: (next: Ct1JournalEntry) => void) => T): Promise<T> {
    return new Promise((resolve, reject) => {
      const key = [this.network, this.wallet]
      const tx = this.db.transaction(table, mode, { durability: 'strict' })
      const store = tx.objectStore(table)
      const read = store.get(key)
      let result: T
      let failure: unknown
      tx.onabort = () => reject(failure ?? tx.error ?? new Error('Payment journal transaction aborted'))
      tx.oncomplete = () => resolve(result)
      read.onsuccess = () => {
        try {
          const entry = readEntry(read.result, this.network, this.wallet)
          result = act(entry, next => {
            readEntry(next, this.network, this.wallet)
            store.put(next, key)
          })
        } catch (err) {
          failure = err
          tx.abort()
        }
      }
    })
  }

  latest(): Promise<Ct1JournalEntry | undefined> {
    return this.transaction('readonly', entry => entry)
  }

  /** Pass the latest receipt ID seen when the customer reviewed checkout (or
   * null on first use). For a retry, pass the ID of the certified exclusion.
   * Each call consumes the refreshed preparation, including on a journal conflict. */
  async sign(previous: string | null, auth: Ct1PaymentAuthorization, refreshed: Ct1PreparedPayment,
    committeeJson: string, decisions: string[]): Promise<Uint8Array> {
    let consumed = false
    try {
      return await this.transaction('readwrite', (current, save) => {
        if (current?.status === 'pending') throw new Error('Previous payment needs certified settlement')
        if ((current?.receipt.txHash ?? null) !== previous) throw new Error('Wallet payment changed since review')
        consumed = true
        const wire = auth.signAt(refreshed, committeeJson, decisions)
        save({ status: 'pending', receipt: auth.pendingReceipt(), wire, committeeJson })
        return wire
      })
    } finally {
      if (!consumed) refreshed.free()
    }
  }

  /** Ask the selected wallet RPC for the certified child and its complete
   * transfer batch. The raw proof goes directly to Rust to preserve u64s. */
  async refresh(txHash: string, post: (body: string) => Promise<string>, verify: Verifier,
    live?: Ct1PaymentAuthorization): Promise<Ct1JournalEntry['status']> {
    const entry = await this.latest()
    if (!entry || entry.receipt.txHash !== txHash) throw new Error('Wallet payment changed since review')
    if (entry.status !== 'pending' && !live) return entry.status
    const { committee, parent, parentHeight } = entry.receipt
    const height = BigInt(parentHeight)
    // JSON-RPC takes integer heights. Preserve every digit above JS's safe integer range.
    const params = `{"committee":"${committee}","parent":"${parent}","parentHeight":${height}}`
    const rpc = (method: string, params: string) =>
      post(`{"jsonrpc":"2.0","id":1,"method":"${method}","params":${params}}`)
    const raw = await rpc('wallet_getDecisionProof', params)
    if (raw.length > 1024 * 1024) throw new Error('Payment decision exceeds limit')
    const proof = JSON.parse(raw).result
    if (proof?.status === 'pending') return 'pending'
    if (proof?.status !== 'finalized' || !Number.isInteger(proof.batchBytes)
      || proof.batchBytes < 4 || proof.batchBytes > 40 * 1024 * 1024) throw new Error('Invalid payment decision')
    const batch = new Uint8Array(proof.batchBytes)
    const pageSize = 32 * 1024
    for (let offset = 0; offset < batch.length; offset += pageSize) {
      const length = Math.min(pageSize, batch.length - offset)
      const page = await rpc('wallet_getDecisionPage',
        `{"committee":"${committee}","height":${height + 1n},"offset":${offset}}`)
      if (page.length > 2 * length + 1024) throw new Error('Payment decision page exceeds limit')
      const hex = JSON.parse(page).result
      if (typeof hex !== 'string' || hex.length !== 2 * length || !/^[a-fA-F0-9]+$/.test(hex)) {
        throw new Error('Incomplete payment decision page')
      }
      for (let i = 0; i < length; i++) batch[offset + i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16)
    }
    return this.settle(txHash, verify, entry.committeeJson, raw, batch, live)
  }

  /** Reconcile the attempt even after its signer process exited. A live
   * approval may continue only once the same certified decision is durable. */
  async settle(txHash: string, verify: Verifier, committeeJson: string, decision: string,
    batch: Uint8Array, live?: Ct1PaymentAuthorization): Promise<'confirmed' | 'excluded'> {
    if (live && live.pendingReceipt().txHash !== txHash) throw new Error('Approval belongs to another attempt')
    const status = await this.transaction('readwrite', (current, save) => {
      if (!current || current.receipt.txHash !== txHash) throw new Error('Wallet payment changed since review')
      if (current.status !== 'pending') return current.status
      const included = verify(this.network, this.wallet, JSON.stringify(current.receipt), current.wire,
        committeeJson, decision, batch)
      const status = included ? 'confirmed' : 'excluded'
      save({ status, receipt: current.receipt, committeeJson: current.committeeJson })
      return status
    })
    if (live && live.settle(committeeJson, decision, batch) !== (status === 'confirmed')) {
      throw new Error('Wallet settlement differs from the saved decision')
    }
    return status
  }
}
