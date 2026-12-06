import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import * as signer from '../pkg/bth_wasm_signer.js'

const read = (path, encoding) => readFile(new URL(path, import.meta.url), encoding)
const fixture = JSON.parse(await read('./fixtures/ct1-payment-reward.json', 'utf8'))
const archive = '../../../../botho-wallet/tests/fixtures/ct1-portable/'
await signer.default({ module_or_path: await read('../pkg/bth_wasm_signer_bg.wasm') })

test('the ordinary web build recovers a certified payment without enabling confidential signing', async () => {
  assert.equal(signer.prepareCt1Payment, undefined)
  const committee = await read(archive + 'committee.json', 'utf8')
  const batch = await read(archive + 'browser-batch.bin')
  const wire = batch.subarray(8, 8 + batch.readUInt32LE(4))
  const decision = '{"result":' + await read(archive + 'browser-decision.json', 'utf8') + '}'
  const receipt = {
    network: 'botho-testnet', wallet: '3653d2adc6976fbea639b3b03c71fd66da440ed9f717786bc8efb82d4021bf1e',
    committee: fixture.request.committee, parent: fixture.request.parent, parentHeight: fixture.request.height,
    txHash: '925c113748f20c95b4223887b52f8a8a4c2f79dcb9af7f6da54f701628099281',
  }
  assert.equal(signer.verifySavedCt1Attempt(receipt.network, receipt.wallet, JSON.stringify(receipt),
    wire, committee, decision, batch), true)
})
