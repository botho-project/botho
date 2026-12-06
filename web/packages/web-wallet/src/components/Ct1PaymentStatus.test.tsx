// @vitest-environment jsdom
import { act, cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { Ct1PaymentStatus } from './Ct1PaymentStatus'

const journal = vi.hoisted(() => ({ latest: vi.fn(), refresh: vi.fn(), close: vi.fn() }))
vi.mock('@botho/wasm-signer', () => ({
  Ct1BrowserJournal: { exists: async () => true, open: async () => journal },
  loadSigner: async () => ({ verifySavedCt1Attempt: vi.fn() }),
}))
vi.mock('@botho/core', () => ({ parseAddress: () => ({ network: 'testnet', spendPublic: new Uint8Array(32) }) }))
vi.mock('../contexts/network', () => ({ useNetwork: () => ({ network: { networkId: 'botho-testnet', rpcEndpoint: '/rpc' } }) }))

afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.resetAllMocks() })

it('keeps watching an unresolved attempt until the certified block arrives', async () => {
  vi.useFakeTimers()
  vi.stubGlobal('indexedDB', {})
  const receipt = { txHash: 'fixture-transfer' }
  let status = 'pending'
  journal.latest.mockImplementation(async () => ({ receipt, status }))
  journal.refresh.mockResolvedValueOnce('pending').mockImplementationOnce(async () => {
    status = 'confirmed'
    return status
  })
  await act(async () => { render(<Ct1PaymentStatus address="training wallet" />) })
  expect(screen.getByText('Your last confidential payment is awaiting a verified result.')).toBeDefined()
  expect(journal.refresh).toHaveBeenCalledTimes(1)
  await act(async () => { await vi.advanceTimersByTimeAsync(4000) })
  expect(screen.getByText('Your last confidential payment was confirmed.')).toBeDefined()
  expect(screen.getByText(receipt.txHash)).toBeDefined()
  await act(async () => { await vi.advanceTimersByTimeAsync(8000) })
  expect(journal.refresh).toHaveBeenCalledTimes(2)
})
