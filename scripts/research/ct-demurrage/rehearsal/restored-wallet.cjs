// Replay the three-payment research fixture with a separately built browser verifier.
// The independent Node implementation opens its four outputs from public BIP39 vectors.
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = require("playwright");
const { decode, portableReceiver } = require("../../ct-opening/tests/reference.cjs");

const sender = Array(23).fill("abandon").concat("art").join(" ");
const receiver = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";
const change = (1n << 64n) - 2n;
const paymentTag = Buffer.alloc(45);
paymentTag.fill(0x35, 1, 33);
paymentTag.writeUInt32LE(950000, 41);

function hash(domain, ...chunks) {
  const h = createHash("sha256").update(domain + "\0");
  for (const chunk of chunks) h.update(chunk);
  return h.digest();
}

// The wire bounds and proof bytes are checked by FixtureChain.append in the browser.
function openPayment(raw, parent, height, destination) {
  assert.equal(raw.toString("ascii", 0, 4), "BCT1");
  assert.equal(raw.readUInt32LE(4), 90);
  assert.deepEqual(raw.subarray(8, 40), Buffer.alloc(32, 0x35));
  assert.deepEqual(raw.subarray(72, 104), parent);
  assert.equal(raw.readBigUInt64LE(104), BigInt(height));
  const fee = raw.readBigUInt64LE(128);
  const count = height === 1012 ? 2 : 1;
  assert.equal(raw[136], count);
  assert.equal(raw[137], count);
  let pos = 138;
  const images = [];
  for (let i = 0; i < count; i++) {
    pos += 20 * 36;
    images.push(raw.subarray(pos, pos + 32).toString("hex"));
    pos += 64;
  }
  const outputs = [];
  for (let i = 0; i < count; i++) {
    // One domestic tag and an authenticated 66-byte memo in each record.
    const size = 1347 + paymentTag.length;
    const opened = decode(raw.subarray(pos, pos + size), {
      index: i, tags: [paymentTag], memo: Buffer.alloc(66, 0x72),
    }, destination);
    outputs.push({ amount: opened.amount, image: opened.image.toString("hex") });
    pos += size;
  }
  return { fee, images, outputs };
}

async function main() {
  const [dir, assets] = process.argv.slice(2);
  const funding = fs.readFileSync(path.join(dir, "funding.bin"));
  const previous = Buffer.alloc(8);
  previous.writeBigUInt64LE(999n);
  let tip = hash("CT1 research parent v1", previous, funding);
  const anchor = tip.toString("hex");
  const owners = new Map([[1000, portableReceiver(sender, 0)], [1001, portableReceiver(sender, 7)],
    [1012, portableReceiver(receiver, change)]]);
  const receipts = [], blocks = [];
  let incoming = 0n, received = 0n, fee, openedOutputs = 0;
  const heights = Array.from({ length: 13 }, (_, i) => 1000 + i);
  assert.deepEqual(fs.readdirSync(dir).filter(name => name.endsWith(".block")).sort(),
    heights.map(height => height + ".block"));
  for (const height of heights) {
    const block = fs.readFileSync(path.join(dir, height + ".block"));
    assert.deepEqual(block.subarray(0, 32), tip);
    assert.equal(block.readBigUInt64LE(32), BigInt(height));
    assert.equal(block.readUInt16LE(40), Number(owners.has(height)));
    if (owners.has(height)) {
      assert.equal(block.readUInt32LE(42), block.length - 46);
      const payment = openPayment(block.subarray(46), tip, height, owners.get(height));
      openedOutputs += payment.outputs.length;
      if (height === 1012) {
        assert.deepEqual(payment.images.slice().sort(), receipts.slice().sort());
        received = payment.outputs.reduce((n, o) => n + o.amount, 0n);
        fee = payment.fee;
      } else {
        incoming += payment.outputs[0].amount;
        receipts.push(payment.outputs[0].image);
      }
    } else {
      assert.equal(block.length, 42);
    }
    tip = hash("Botho CT1 research block v1", block);
    blocks.push({ bytes: [...block], tip: tip.toString("hex") });
  }
  assert.equal(openedOutputs, 4);
  assert.equal(new Set(receipts).size, 2);
  assert.ok(received > 0n && fee > 0n);
  assert.equal(incoming, received + fee);
  assert.equal(tip.toString("hex"), fs.readFileSync(path.join(dir, "tip.hex"), "utf8").trim());

  const browser = await chromium.launch({ channel: process.env.CT1_BROWSER_CHANNEL || undefined });
  try {
    const page = await browser.newPage();
    await page.route("http://localhost/**", route => {
      const name = new URL(route.request().url()).pathname;
      if (name === "/") return route.fulfill({ contentType: "text/html", body: "<title>CT1 rehearsal</title>" });
      if (name === "/proof.js" || name === "/proof_bg.wasm") {
        return route.fulfill({ path: path.join(assets, name.slice(1)),
          contentType: name.endsWith(".js") ? "text/javascript" : "application/wasm" });
      }
      return route.abort();
    });
    await page.goto("http://localhost/");
    await page.evaluate(async ({ funding, anchor, blocks }) => {
      const m = await import("/proof.js");
      await m.default();
      const chain = new m.FixtureChain(Uint8Array.from(funding));
      const tip = () => Array.from(chain.tip(), b => b.toString(16).padStart(2, "0")).join("");
      try {
        if (tip() !== anchor) throw Error("browser funding root differs");
        for (const block of blocks) {
          chain.append(Uint8Array.from(block.bytes));
          if (tip() !== block.tip) throw Error("browser block hash differs");
        }
      } finally {
        chain.free();
      }
    }, { funding: [...funding], anchor, blocks });
    console.log(JSON.stringify({ browser: browser.version(), node: process.version,
      openssl: process.versions.openssl, blocks: blocks.length, payments: owners.size,
      opened_outputs: openedOutputs, matched_spent_images: receipts.length, start_picocredits: String(incoming),
      fee_picocredits: String(fee), received_picocredits: String(received),
      funding_root: anchor, tip: tip.toString("hex") }, null, 2));
  } finally {
    await browser.close();
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
