// Run against the release ct1-payment WebAssembly build.
import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import http from 'node:http'
import { stripTypeScriptTypes } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { chromium } from '@playwright/test'

const read = (name, encoding) => readFile(new URL(name, import.meta.url), encoding)

test('two browser tabs share one pending wire and a new browser can settle it', async () => {
  const fixture = JSON.parse(await read('./fixtures/ct1-payment-reward.json', 'utf8'))
  const archive = '../../../../botho-wallet/tests/fixtures/ct1-portable/'
  const committee = await read(archive + 'committee.json', 'utf8')
  const decision = '{"result":' + await read(archive + 'browser-decision.json', 'utf8') + '}'
  const batch = await read(archive + 'browser-batch.bin')
  const assets = new Map([
    ['/', ['text/html', '<title>Payment journal test</title>']],
    ['/journal.js', ['text/javascript', stripTypeScriptTypes(await read('../src/ct1-journal.ts', 'utf8'))]],
    ['/signer.js', ['text/javascript', await read('../pkg/bth_wasm_signer.js')]],
    ['/bth_wasm_signer_bg.wasm', ['application/wasm', await read('../pkg/bth_wasm_signer_bg.wasm')]],
  ])
  const server = http.createServer((request, response) => {
    const asset = assets.get(request.url)
    if (!asset) { response.writeHead(404).end(); return }
    response.writeHead(200, { 'Content-Type': asset[0] }).end(asset[1])
  })
  const dir = await mkdtemp(join(tmpdir(), 'botho-ct1-browser-'))
  let browser
  async function open() {
    browser = await chromium.launchPersistentContext(dir, {
      executablePath: process.env.CT_BROWSER_EXECUTABLE,
      args: ['--disable-background-networking'],
    })
    return browser
  }
  async function prepareTab() {
    const page = await browser.newPage()
    await page.goto('http://127.0.0.1:' + server.address().port)
    await page.evaluate(async ({ fixture, committee }) => {
      const signer = await import('/signer.js')
      await signer.default()
      const { Ct1BrowserJournal } = await import('/journal.js')
      const phrase = [...Array(23).fill('abandon'), 'art'].join(' ')
      const prepare = () => signer.prepareCt1Payment('botho-testnet', phrase,
        JSON.stringify(fixture.request), JSON.stringify(fixture.context), new BigUint64Array())
      // Default spend public key of the public training payer.
      const wallet = '3653d2adc6976fbea639b3b03c71fd66da440ed9f717786bc8efb82d4021bf1e'
      window.journal = await Ct1BrowserJournal.open('botho-testnet', wallet)
      window.sign = async () => {
        const approval = prepare().authorize()
        try { return await window.journal.sign(null, approval, prepare(), committee, []) }
        finally { approval.free() }
      }
    }, { fixture, committee })
    return page
  }
  try {
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
    await open()
    const tabs = [await prepareTab(), await prepareTab()]
    const refused = await tabs[0].evaluate(async () => {
      const put = IDBObjectStore.prototype.put
      IDBObjectStore.prototype.put = () => { throw new DOMException('Full test journal', 'QuotaExceededError') }
      try { await window.sign(); return false }
      catch (error) { return error.name === 'QuotaExceededError' && await window.journal.latest() === undefined }
      finally { IDBObjectStore.prototype.put = put }
    })
    assert.equal(refused, true)
    const attempts = await Promise.allSettled(tabs.map(page => page.evaluate(() => window.sign())))
    assert.equal(attempts.filter(attempt => attempt.status === 'fulfilled').length, 1)
    assert.match(attempts.find(attempt => attempt.status === 'rejected').reason.message, /needs certified settlement/)
    const { receipt } = await tabs[0].evaluate(() => window.journal.latest())
    await browser.close()
    await open()
    const recovered = await browser.newPage()
    await recovered.goto('http://127.0.0.1:' + server.address().port)
    const state = await recovered.evaluate(async ({ receipt, decision, batch }) => {
      const { Ct1BrowserJournal } = await import('/journal.js')
      const signer = await import('/signer.js')
      await signer.default()
      const journal = await Ct1BrowserJournal.open(receipt.network, receipt.wallet)
      const current = await journal.latest()
      const pending = await journal.refresh(receipt.txHash, async () => '{"result":{"status":"pending"}}',
        signer.verifySavedCt1Attempt)
      const result = await journal.refresh(receipt.txHash, async request => {
        const { method, params } = JSON.parse(request)
        if (method === 'wallet_getDecisionProof' && params.parent === receipt.parent) return decision
        if (method === 'wallet_getDecisionPage' && params.offset === 0) return JSON.stringify({ result: batch })
        throw new Error('Unexpected settlement lookup')
      }, signer.verifySavedCt1Attempt)
      const latest = await journal.latest()
      journal.close()
      return [current.status, current.receipt.txHash, pending, result, latest.status, 'wire' in latest]
    }, { receipt, decision, batch: batch.toString('hex') })
    assert.deepEqual(state, ['pending', receipt.txHash, 'pending', 'excluded', 'excluded', false])
  } finally {
    await browser?.close()
    await new Promise(resolve => server.close(resolve))
    await rm(dir, { recursive: true, force: true })
  }
})
