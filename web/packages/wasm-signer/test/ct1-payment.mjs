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
