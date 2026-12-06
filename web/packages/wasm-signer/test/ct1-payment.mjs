import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { gunzipSync } from 'node:zlib'
import init, { prepareCt1Payment } from '../pkg/bth_wasm_signer.js'

const fixture = (name) => readFile(new URL('./fixtures/' + name, import.meta.url))
const reward = JSON.parse(await fixture('ct1-payment-reward.json'))
const receipts = JSON.parse(gunzipSync(await fixture('ct1-payment-receipts.json.gz')))
// Public BIP39 test identities from private rehearsal chains.
const payer = [...Array(23).fill('abandon'), 'art'].join(' ')
const customer = 'ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic'
await init({ module_or_path: await readFile(new URL('../pkg/bth_wasm_signer_bg.wasm', import.meta.url)) })

function prepare(network, phrase, request, context) {
  return prepareCt1Payment(network, phrase, JSON.stringify(request), JSON.stringify(context), new BigUint64Array())
}

for (const [name, network, phrase, f] of [
  ['one mature reward', 'botho-testnet', payer, reward],
  ['two returning receipts', 'botho-mainnet', customer, receipts],
]) {
  test(name + ' signs the retained quote once at the exact fee ceiling', () => {
    const req = { ...f.request, maxFeePicocredits: f.expectedFee }
    const p = prepare(network, phrase, req, f.context)
    const terms = p.terms()
    req.amountPicocredits = '1'
    assert.deepEqual(terms, {
      amountPicocredits: f.request.amountPicocredits, recipient: f.request.recipient,
      feePicocredits: f.expectedFee, changePicocredits: f.expectedChange,
      committee: f.request.committee, parent: f.request.parent, height: f.request.height,
      lastSpendHeight: (BigInt(f.request.height) + 20n).toString(),
    })
    terms.feePicocredits = '0'
    assert.equal(p.terms().feePicocredits, f.expectedFee)
    assert.ok(p.approve().length > 0)
    assert.throws(() => p.approve())
    assert.throws(() => prepare(network, phrase, { ...req, amountPicocredits: f.request.amountPicocredits,
      maxFeePicocredits: (BigInt(f.expectedFee) - 1n).toString() }, f.context), /maximum/)
  })
}

test('local network, committee, parent, real input and review lifetime are enforced', () => {
  const { request, context } = reward
  const check = (r, c) => prepare('botho-testnet', payer, r, c)
  const zero = '00'.repeat(32)
  assert.throws(() => prepare('botho-mainnet', payer, request, context), /another wallet network/)
  assert.throws(() => check(request, { ...context, committee: zero }), /committee/)
  assert.throws(() => check(request, { ...context, parent: zero }), /parent/)
  assert.throws(() => check(request, { ...context, height: context.height + 1 }), /height/)
  assert.throws(() => check(request, { ...context, records: context.records.slice(1) }), /funding set/)
  assert.throws(() => prepare('botho-testnet', customer, request, context), /does not own/)
  const cancelled = check(request, context)
  cancelled.free()
  assert.throws(() => cancelled.approve())
})

test('one review signs on the certified child and preserves a full-width proof nonce', async () => {
  const archive = new URL('../../../../botho-wallet/tests/fixtures/ct1-portable/', import.meta.url)
  const committee = await readFile(new URL('committee.json', archive), 'utf8')
  const raw = await readFile(new URL('browser-decision.json', archive), 'utf8')
  const response = '{"jsonrpc":"2.0","id":1,"result":' + raw + '}'
  const parent = '3c01b34b25908ef8cca870470e27e91c1cbb91426d1f35a861aa2187e950efbb'
  const request = { ...reward.request, height: '36', parent }
  const context = { ...reward.context, height: 36, grossIssuance: '1800000000000000', parent }
  const reviewed = () => prepare('botho-testnet', payer, reward.request, reward.context)
  const refreshed = (r = request, c = context) => prepare('botho-testnet', payer, r, c)
  const original = reviewed()
  assert.equal(original.terms().lastSpendHeight, '55')
  assert.ok(original.approveAt(refreshed(), committee, [response]).length > 0)
  assert.throws(() => original.approve())
  assert.throws(() => reviewed().approveAt(refreshed(), committee, []), /one finalized decision/)
  assert.throws(() => reviewed().approveAt(refreshed(), committee, [JSON.stringify(JSON.parse(response))]), /differs from decision header/)
  assert.throws(() => reviewed().approveAt(refreshed({ ...request, amountPicocredits: '1' }), committee, [response]), /terms changed/)
  const alternate = structuredClone(request)
  alternate.rings[0].spend = alternate.rings[0].ring.find(p => p.id !== alternate.rings[0].spend.id)
  assert.throws(() => reviewed().approveAt(refreshed(alternate), committee, [response]), /funding changed/)
  assert.throws(() => reviewed().approveAt(refreshed({ ...request, height: '55' }, { ...context, height: 55 }), committee, [response]), /expired/)
})

test('one approval can sign again only after the exact prior attempt is certified absent', async () => {
  const archive = new URL('../../../../botho-wallet/tests/fixtures/ct1-portable/', import.meta.url)
  const committee = await readFile(new URL('committee.json', archive), 'utf8')
  const raw = await readFile(new URL('browser-decision.json', archive), 'utf8')
  const response = '{"jsonrpc":"2.0","id":1,"result":' + raw + '}'
  const batch = await readFile(new URL('browser-batch.bin', archive))
  const request = structuredClone(reward.request)
  request.rings[0].spend = request.rings[0].ring.find(p => p.id !== request.rings[0].spend.id)
  const atReview = () => prepare('botho-testnet', payer, request, reward.context)
  const parent = '3c01b34b25908ef8cca870470e27e91c1cbb91426d1f35a861aa2187e950efbb'
  const atChild = () => prepare('botho-testnet', payer, { ...request, parent, height: '36' },
    { ...reward.context, parent, height: 36, grossIssuance: '1800000000000000' })
  const auth = atReview().authorize()
  try {
    assert.ok(auth.signAt(atReview(), committee, []).length > 0)
    assert.throws(() => auth.signAt(atChild(), committee, [response]), /needs certified settlement/)
    assert.throws(() => auth.settle(committee, response, new Uint8Array(4)), /differs from certified/)
    assert.throws(() => auth.settle(committee, '{"result":{"status":"pending"}}', batch))
    assert.throws(() => auth.signAt(atChild(), committee, [response]), /needs certified settlement/)
    assert.equal(auth.settle(committee, response, batch), false)
    assert.throws(() => auth.signAt(atReview(), committee, []), /precedes certified exclusion/)
    assert.ok(auth.signAt(atChild(), committee, [response]).length > 0)
    assert.throws(() => auth.settle(committee, response, batch), /wrong decision header/)
  } finally { auth.free() }
})

test('a new signer can recover the included or excluded attempt using only its public receipt', async () => {
  const { verifySavedCt1Attempt } = await import('../pkg/bth_wasm_signer.js')
  const archive = new URL('../../../../botho-wallet/tests/fixtures/ct1-portable/', import.meta.url)
  const committee = await readFile(new URL('committee.json', archive), 'utf8')
  const decision = '{"result":' + await readFile(new URL('browser-decision.json', archive), 'utf8') + '}'
  const batch = await readFile(new URL('browser-batch.bin', archive))
  const atReview = () => prepare('botho-testnet', payer, reward.request, reward.context)
  const auth = atReview().authorize()
  const wire = auth.signAt(atReview(), committee, [])
  const r = auth.pendingReceipt()
  auth.free()
  const check = (receipt, bytes, body = batch) => verifySavedCt1Attempt('botho-testnet', r.wallet,
    JSON.stringify(receipt), bytes, committee, decision, body)
  assert.equal(check(r, wire), false)
  assert.throws(() => check({ ...r, parentHeight: '36' }, wire))
  assert.throws(() => check({ ...r, parent: '00'.repeat(32) }, wire))
  assert.throws(() => check({ ...r, wallet: '00'.repeat(32) }, wire), /another wallet/)
  assert.throws(() => check({ ...r, committee: '00'.repeat(32) }, wire), /wallet pin/)
  assert.throws(() => check(r, wire, batch.subarray(1)), /differs from certified/)
  const included = batch.subarray(8, 8 + batch.readUInt32LE(4))
  const actual = '925c113748f20c95b4223887b52f8a8a4c2f79dcb9af7f6da54f701628099281'
  assert.throws(() => check(r, included), /saved wire differs/)
  assert.equal(check({ ...r, txHash: actual }, included), true)
})
