import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button, Card } from '@botho/ui'
import { parseAddress } from '@botho/core'
import { Ct1BrowserJournal, loadSigner, type Ct1JournalEntry } from '@botho/wasm-signer'
import { useNetwork } from '../contexts/network'

/** Recover the most recent confidential send from this browser when the
 * dashboard opens. The node sees the committee and block coordinates only. */
export function Ct1PaymentStatus({ address }: { address: string }) {
  const { t } = useTranslation('wallet')
  const { network } = useNetwork()
  const [entry, setEntry] = useState<Ct1JournalEntry>()
  const [failed, setFailed] = useState(false)
  const [checking, setChecking] = useState(false)
  const [retry, setRetry] = useState(0)

  useEffect(() => setEntry(undefined), [address, network.networkId])

  useEffect(() => {
    const controller = new AbortController()
    let journal: Ct1BrowserJournal | undefined
    let relevant = false
    let pending = false
    let timer: ReturnType<typeof setTimeout> | undefined
    async function recover() {
      setFailed(false)
      if (typeof indexedDB === 'undefined' || !await Ct1BrowserJournal.exists()) return
      const account = parseAddress(address)
      const chain = network.networkId
      if (chain !== 'botho-testnet' && chain !== 'botho-mainnet') return
      if (chain !== `botho-${account.network}`) return
      relevant = true
      const wallet = Array.from(account.spendPublic, byte => byte.toString(16).padStart(2, '0')).join('')
      journal = await Ct1BrowserJournal.open(chain, wallet)
      const latest = await journal.latest()
      if (controller.signal.aborted) return
      setEntry(latest)
      if (!latest || latest.status !== 'pending') return
      setChecking(true)
      const { verifySavedCt1Attempt } = await loadSigner()
      if (!verifySavedCt1Attempt) throw new Error('Confidential verifier unavailable')
      const result = await journal.refresh(latest.receipt.txHash, async body => {
        const response = await fetch(network.rpcEndpoint, {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body,
          signal: AbortSignal.any([controller.signal, AbortSignal.timeout(15_000)]),
          credentials: 'omit', redirect: 'error', cache: 'no-store',
        })
        if (!response.ok) throw new Error('Wallet RPC unavailable')
        return response.text()
      }, verifySavedCt1Attempt)
      pending = result === 'pending'
      const updated = await journal.latest()
      if (!controller.signal.aborted) setEntry(updated)
    }
    recover().catch(() => {
      if (relevant && !controller.signal.aborted) setFailed(true)
    }).finally(() => {
      journal?.close()
      if (!controller.signal.aborted) {
        setChecking(false)
        if (pending) timer = setTimeout(() => setRetry(n => n + 1), 4000)
      }
    })
    return () => {
      controller.abort()
      clearTimeout(timer)
    }
  }, [address, network.networkId, network.rpcEndpoint, retry])

  if (!entry && !failed) return null
  return <Card className="space-y-2" role="status">
    <p>{t(`ct1.${entry?.status ?? 'unavailable'}`)}</p>
    {entry && <code className="block break-all text-xs">{entry.receipt.txHash}</code>}
    {failed && entry && <p>{t('ct1.unavailable')}</p>}
    {(entry?.status === 'pending' || failed) &&
      <Button variant="secondary" size="sm" disabled={checking} onClick={() => setRetry(n => n + 1)}>
        {t('ct1.check')}
      </Button>}
  </Card>
}
