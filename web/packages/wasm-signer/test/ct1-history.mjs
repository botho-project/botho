import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import init, { openCt1History } from '../pkg/bth_wasm_signer.js'

const archive = JSON.parse(await readFile(new URL('./fixtures/ct1-history.json', import.meta.url)))
const funding = Buffer.from(archive.funding, 'base64')
const blocks = archive.blocks.map((block) => Buffer.from(block, 'base64'))
// Public BIP39 fixture accounts.
const accounts = {
  sender: [...Array(23).fill('abandon'), 'art'].join(' '),
  recipient: 'legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title',
}
await init({ module_or_path: await readFile(new URL('../pkg/bth_wasm_signer_bg.wasm', import.meta.url)) })

test('confirmed receipts and spent state match the native wallet at both checkpoints', () => {
  for (const phase of ['before', 'after']) {
    const reader = openCt1History('testnet', funding, archive.fundingRoot, archive[phase])
    try {
      assert.throws(() => reader.history(accounts.sender, new BigUint64Array()), /not reached/)
      for (const block of phase === 'before' ? blocks.slice(0, -1) : blocks) reader.append(block)
      for (const [role, mnemonic] of Object.entries(accounts)) {
        assert.deepEqual(reader.history(mnemonic, BigUint64Array.of(7n)), archive.expected[phase][role])
      }
      assert.throws(() => reader.append(blocks.at(-1)), /already been reached/)
    } finally {
      reader.free()
    }
  }
})

test('requires a testnet wallet and the pinned funding checkpoint', () => {
  assert.throws(() => openCt1History('mainnet', funding, archive.fundingRoot, archive.after), /testnet wallet/)
  assert.throws(() => openCt1History('testnet', funding, '0'.repeat(64), archive.after), /funding root mismatch/)
})
