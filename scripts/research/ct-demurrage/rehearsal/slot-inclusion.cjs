// Drive a browser wallet and a separate native validator against the inactive CT1 fixture.
const { chromium } = require('playwright');
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const { once } = require('node:events');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const { createInterface } = require('node:readline');

const selector = 'proof_experiment::combined::ownership::wallet_transfer::chain::slots::timed_browser_inclusion';
const maxTx = 102400;

function digest(domain, data) {
  return createHash('sha256').update(domain).update(data).digest('hex');
}

function block(parent, height, tx) {
  const head = Buffer.alloc(tx ? 46 : 42);
  Buffer.from(parent, 'hex').copy(head);
  head.writeBigUInt64LE(BigInt(height), 32);
  head.writeUInt16LE(tx ? 1 : 0, 40);
  if (!tx) return head;
  head.writeUInt32LE(tx.length, 42);
  return Buffer.concat([head, tx]);
}

function check(value, message) {
  if (!value) throw Error(message);
}

async function walletAction({ count, delay, height, tip, warmup }) {
  if (delay) await new Promise(resolve => setTimeout(resolve, delay));
  const begin = performance.now();
  if (!globalThis.wallet) {
    const mod = await import('/proof.js');
    await mod.default();
    mod.warm_generators();
    const funding = new Uint8Array(await (await fetch('/funding')).arrayBuffer());
    globalThis.wallet = { mod, funding, chain: new mod.FixtureChain(funding), height: 1000 };
  }
  if (warmup) return;
  const w = globalThis.wallet;
  const framed = (parent, h, tx) => {
    const out = new Uint8Array(tx ? 46 + tx.length : 42);
    out.set(parent);
    const view = new DataView(out.buffer);
    view.setBigUint64(32, BigInt(h), true);
    view.setUint16(40, tx ? 1 : 0, true);
    if (tx) {
      view.setUint32(42, tx.length, true);
      out.set(tx, 46);
    }
    return out;
  };
  const mirror = new w.mod.FixtureChain(w.funding);
  try {
    if (height === 1001 && w.height === 1000) {
      const empty = framed(w.chain.tip(), w.height);
      w.chain.append(empty);
      mirror.append(empty);
      w.height++;
    }
    const expected = Uint8Array.from(tip.match(/../g), b => parseInt(b, 16));
    if (height !== w.height || !mirror.tip().every((v, i) => v === expected[i])) {
      throw Error('browser public checkpoint differs');
    }
    const prepared = performance.now();
    const tx = w.chain.spend(expected, count, 1, 2);
    const signed = performance.now();
    mirror.append(framed(expected, height, tx));
    const verified = performance.now();
    const response = await fetch('/submit/' + height, { method: 'POST', body: tx });
    if (response.status !== 202) throw Error('fixture receiver refused transaction');
    return { height, bytes: tx.length, setup_ms: prepared - begin, signing_ms: signed - prepared,
      wallet_verification_ms: verified - signed, http_ack_ms: performance.now() - verified };
  } finally {
    mirror.free();
  }
}

async function trial(browser, server, base, native, funding, output, spec) {
  fs.mkdirSync(output);
  fs.copyFileSync(funding, path.join(output, 'funding.bin'));
  const page = await browser.newPage();
  let child;
  let timer;
  const receipts = [];
  const proofs = new Map();
  const events = [];
  try {
    await page.route('**/*', route => new URL(route.request().url()).origin === base ?
      route.continue() : route.abort());
    await page.goto(base);
    if (!spec.cold) await page.evaluate(walletAction, { warmup: true });
    child = spawn(native, [selector, '--ignored', '--exact', '--nocapture', '--test-threads=1'], {
      env: { ...process.env, CT_CHAIN_DIR: output }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    const exit = once(child, 'close');
    let stderr = '';
    child.stderr.on('data', data => { stderr += data; });
    timer = setTimeout(() => { child.kill('SIGKILL'); page.close().catch(() => {}); }, 45000);
    server.submit = (height, tx) => {
      check([1000, 1001].includes(height) && !proofs.has(height), 'unexpected wallet delivery');
      proofs.set(height, tx);
      const length = Buffer.alloc(4);
      length.writeUInt32LE(tx.length);
      child.stdin.write(Buffer.concat([length, tx]));
      fs.writeFileSync(path.join(output, height + '.tx'), tx, { flag: 'wx' });
    };
    const lines = createInterface({ input: child.stdout });
    for await (const line of lines) {
      const marker = line.indexOf('CT_SLOT ');
      if (marker < 0) continue;
      const [type, h, ...fields] = line.slice(marker + 8).split(' ');
      const height = Number(h);
      events.push({ type, height, fields });
      if (type === 'OPEN') {
        const delay = height === 1000 ? spec.delay : 0;
        receipts.push(await page.evaluate(walletAction,
          { count: spec.count, delay, height, tip: fields[0], warmup: false }));
      }
    }
    const [code] = await exit;
    check(code === 0, 'native verifier failed: ' + stderr);
    const snapshot = fs.readFileSync(funding);
    const anchorHeight = Buffer.alloc(8);
    anchorHeight.writeBigUInt64LE(999n);
    let tip = digest('CT1 research parent v1\0', Buffer.concat([anchorHeight, snapshot]));
    let included = null;
    const closes = events.filter(e => e.type === 'CLOSE');
    check(closes.length >= 1 && closes.length <= 2 && closes.length === receipts.length, 'slot count');
    for (let i = 0; i < closes.length; i++) {
      const height = 1000 + i;
      const opened = events.find(e => e.type === 'OPEN' && e.height === height);
      const proof = events.find(e => e.type === 'PROOF' && e.height === height);
      const tx = proofs.get(height);
      const id = digest('Botho CT1 research transaction v1\0', tx);
      check(opened.fields[0] === tip && proof.fields[0] === id &&
        Number(proof.fields[1]) === tx.length && receipts[i].bytes === tx.length, 'transfer binding');
      const close = closes[i];
      const accepted = close.fields[1] !== '-';
      check(close.height === height && Number(close.fields[2]) >= (i + 1) * 5000000, 'early close');
      if (accepted) {
        const stage = events.find(e => e.type === 'STAGED' && e.height === height);
        check(i === closes.length - 1 && close.fields[1] === id &&
          Number(proof.fields[3]) <= Number(stage.fields[0]) &&
          Number(stage.fields[0]) < (i + 1) * 5000000, 'inclusion outside deadline');
        included = height;
      }
      tip = digest('Botho CT1 research block v1\0', block(tip, height, accepted ? tx : null));
      check(tip === close.fields[0], 'independent closing hash');
    }
    const restored = events.find(e => e.type === 'RESTORED');
    check(restored.height === 1000 + closes.length && restored.fields[0] === tip &&
      Number(restored.fields[1]) === (included ? spec.count : 0), 'cold ledger state');
    const row = { ...spec, included, receipts, events };
    fs.writeFileSync(path.join(output, 'result.json'), JSON.stringify(row, null, 2) + '\n');
    return row;
  } finally {
    clearTimeout(timer);
    server.submit = null;
    if (child && child.exitCode === null && child.signalCode === null) child.kill();
    await page.close();
  }
}

async function main() {
  const [native, assets, funding, output, mode] = process.argv.slice(2);
  check(output && (!mode || mode === '--smoke'), 'usage: node slot-inclusion.cjs NATIVE BROWSER_ASSETS FUNDING NEW_OUTPUT [--smoke]');
  fs.mkdirSync(output);
  const files = new Map([
    ['/proof.js', ['text/javascript', fs.readFileSync(path.join(assets, 'proof.js'))]],
    ['/proof_bg.wasm', ['application/wasm', fs.readFileSync(path.join(assets, 'proof_bg.wasm'))]],
    ['/funding', ['application/octet-stream', fs.readFileSync(funding)]],
    ['/', ['text/html', Buffer.from('<!doctype html><title>CT1 slot rehearsal</title>')]],
  ]);
  const server = http.createServer(async (req, res) => {
    try {
      if (req.method === 'GET' && files.has(req.url)) {
        const [type, data] = files.get(req.url);
        res.writeHead(200, { 'Content-Type': type });
        return res.end(data);
      }
      const match = /^\/submit\/(1000|1001)$/.exec(req.url);
      if (req.method !== 'POST' || !match || !server.submit) { res.writeHead(404); return res.end(); }
      const chunks = [];
      let size = 0;
      for await (const chunk of req) {
        size += chunk.length;
        if (size > maxTx) { res.writeHead(413); return res.end(); }
        chunks.push(chunk);
      }
      server.submit(Number(match[1]), Buffer.concat(chunks));
      res.writeHead(202);
      res.end();
    } catch (error) { res.writeHead(400); res.end(String(error)); }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  try {
    browser = await chromium.launch();
    const base = 'http://127.0.0.1:' + server.address().port;
    const matrix = [];
    for (const count of [1, 4, 16]) {
      for (const delay of [0, 2500, 4250]) matrix.push({ count, delay, cold: false });
      matrix.push({ count, delay: 0, cold: true });
    }
    const rows = [];
    for (let repeat = 0; repeat < (mode ? 1 : 3); repeat++) {
      const cases = mode ? [matrix[8], matrix[10]] : repeat % 2 ? [...matrix].reverse() : matrix;
      for (const spec of cases) {
        const name = [repeat, spec.count, spec.delay, spec.cold ? 'cold' : 'warm'].join('-');
        const row = await trial(browser, server, base, native, funding, path.join(output, name), spec);
        rows.push({ name, ...row });
        console.log(name, row.included === null ? 'expired' : row.included);
      }
    }
    fs.writeFileSync(path.join(output, 'summary.json'),
      JSON.stringify({ browser: browser.version(), slot_ms: 5000, rows }, null, 2) + '\n');
  } finally {
    if (browser) await browser.close();
    server.close();
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
