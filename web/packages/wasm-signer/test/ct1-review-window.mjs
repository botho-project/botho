// Independent checkout quotes for the same public training reward. No transaction is signed.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import init, { prepareCt1Payment } from '../pkg/bth_wasm_signer.js'

const read = name => readFile(new URL(name, import.meta.url))
const fixture = JSON.parse(await read('./fixtures/ct1-payment-reward.json'))
const phrase = [...Array(23).fill('abandon'), 'art'].join(' ')
await init({ module_or_path: await read('../pkg/bth_wasm_signer_bg.wasm') })
const start = Number(fixture.request.height), count = 280, windows = [1, 5, 6, 7]
const reward = 50_000_000_000_000n
assert.equal(BigInt(fixture.context.grossIssuance), BigInt(start) * reward)
function quote(height, issuanceHeight = height) {
  const q = { ...fixture.request, height: String(height) }
  const c = { ...fixture.context, height, grossIssuance: String(BigInt(issuanceHeight) * reward) }
  const payment = prepareCt1Payment('botho-testnet', phrase, JSON.stringify(q), JSON.stringify(c), new BigUint64Array())
  try { return BigInt(payment.terms().feePicocredits) } finally { payment.free() }
}
const fees = Array.from({ length: count + Math.max(...windows) }, (_, i) => quote(start + i))
assert.equal(String(fees[0]), fixture.expectedFee)
const rows = windows.map(blocks => {
  const differences = fees.slice(0, count).map((fee, i) => fees[i + blocks] - fee)
  const higher = differences.filter(v => v > 0n), lower = differences.filter(v => v < 0n)
  return { blocks, equal: count - higher.length - lower.length, higher: higher.length, lower: lower.length,
    largestIncreasePico: String(higher.reduce((a, b) => a > b ? a : b, 0n)) }
})
console.log(JSON.stringify({ firstStart: start, lastStart: start + count - 1, starts: count, rows,
  quoteAt73Pico: String(fees[73 - start]), quoteAt79Pico: String(fees[79 - start]),
  height73WithIssuance79Pico: String(quote(73, 79)), height79WithIssuance73Pico: String(quote(79, 73)) }, null, 2))
