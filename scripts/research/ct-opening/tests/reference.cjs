// Independent wire, Ristretto, ML-KEM, HKDF and AEAD implementation for public fixtures.
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { RistrettoPoint: Point } = require("@noble/curves/ed25519");
const cat = (...parts) => Buffer.concat(parts);
const bytes = (point) => Buffer.from(point.toRawBytes());
function le(value, width) {
  const result = Buffer.alloc(width);
  let v = BigInt(value);
  for (let i = 0; i < width; i++) {
    result[i] = Number(v & 255n);
    v >>= 8n;
  }
  assert.equal(v, 0n);
  return result;
}
const number = (raw) =>
  BigInt("0x" + Buffer.from(raw).reverse().toString("hex"));
const hash = (alg, ...parts) =>
  crypto
    .createHash(alg)
    .update(cat(...parts))
    .digest();
const label = (s) => Buffer.from(s + "\0", "ascii");
const scalarOrder = 2n ** 252n + 27742317777372353535851937790883648493n;
const mul = (point, n) => (n === 0n ? Point.ZERO : point.multiply(n));
const H = Point.hashToCurve(
  hash(
    "blake2b512",
    Buffer.from("mc_onetime_key_hash_to_point"),
    bytes(Point.BASE),
  ),
);
const genesis = Buffer.alloc(32, 0x35),
  network = 90;
const spend = Point.BASE.multiply(5n),
  view = 3n;
// Botho's public fixture key is ML-KEM.KeyGen(ChaCha20Rng([0x42;32])).
// OpenSSL accepts the 64-byte d||z as the PKCS#8 seed choice.
function kemPrivateKey(rngSeed) {
  const rng = crypto.createCipheriv("chacha20", rngSeed, Buffer.alloc(16));
  return crypto.createPrivateKey({
    format: "der",
    type: "pkcs8",
    key: cat(
      Buffer.from("3054020100300b060960864801650304040204428040", "hex"),
      rng.update(Buffer.alloc(64)),
    ),
  });
}
const key = kemPrivateKey(Buffer.alloc(32, 0x42));
const vectorReceiver = { view, spend, key };

// Canonical BIP39 wallet fixture, independently derived from its public phrase.
function portableReceiver(phrase = Array(23).fill("abandon").concat("art").join(" "), index = 7n) {
  const bip39 = crypto.pbkdf2Sync(phrase, "mnemonic", 2048, 64, "sha512");
  const hmac = (key, data) => crypto.createHmac("sha512", key).update(data).digest();
  let node = hmac("ed25519 seed", bip39);
  for (const index of [44, 866, 0]) {
    const child = Buffer.alloc(4);
    child.writeUInt32BE(0x80000000 + index);
    node = hmac(node.subarray(32), cat(Buffer.alloc(1), node.subarray(0, 32), child));
  }
  const scalar = (purpose) => number(crypto.hkdfSync(
    "sha512", node.subarray(0, 32), "botho-ristretto255-" + purpose, "", 64,
  )) % scalarOrder;
  const rootView = scalar("view");
  const offset = number(hash("blake2b512", Buffer.from("bth_subaddress"), le(rootView, 32), le(index, 32)));
  const subaddressSpend = (scalar("spend") + offset) % scalarOrder;
  const kemSeed = Buffer.from(crypto.hkdfSync("sha256", bip39, "botho-pq-v1", "kem-seed", 32));
  return { view: rootView, spend: mul(Point.BASE, subaddressSpend), subaddressSpend, key: kemPrivateKey(kemSeed) };
}
const memo = cat(
  Buffer.from([2, 0]),
  Buffer.from(Array.from({ length: 64 }, (_, i) => (i * 71 + 247) & 255)),
);
const tags = (n) =>
  Array.from({ length: n }, (_, i) =>
    cat(Buffer.from([0]), genesis, le(i, 8), le(30000, 4)),
  );
const cases = [
  {
    file: "plain",
    index: 0,
    r: 7n,
    amount: 9007199254740993n,
    blind: 19n,
    tags: [],
    memo: null,
  },
  {
    file: "order",
    index: 15,
    r: 11n,
    amount: 2n ** 64n - 1n,
    blind: 23n,
    tags: tags(32),
    memo,
  },
  {
    file: "zero",
    index: 2,
    r: 13n,
    amount: 0n,
    blind: 0n,
    tags: [],
    memo: null,
  },
];
function keys(kemSecret, ephemeral, target, index, receiver = vectorReceiver) {
  const ikm = cat(bytes(Point.fromHex(ephemeral).multiply(receiver.view)), kemSecret);
  const suffix = cat(ephemeral, target, le(index, 4));
  return (field) => ({
    key: Buffer.from(
      crypto.hkdfSync(
        "sha256",
        ikm,
        genesis,
        cat(label("BOTHO_CT1_" + field + "_KEY"), suffix),
        32,
      ),
    ),
    nonce: hash(
      "sha256",
      label("BOTHO_CT1_" + field + "_NONCE"),
      suffix,
    ).subarray(0, 12),
  });
}
function crypt(encrypt, material, ad, input) {
  const { key, nonce } = material;
  const cipher = (encrypt ? crypto.createCipheriv : crypto.createDecipheriv)(
    "chacha20-poly1305",
    key,
    nonce,
    { authTagLength: 16 },
  );
  const body = encrypt ? input : input.subarray(0, -16);
  cipher.setAAD(ad, { plaintextLength: body.length });
  if (!encrypt) cipher.setAuthTag(input.subarray(-16));
  const result = cat(cipher.update(body), cipher.final());
  return encrypt ? cat(result, cipher.getAuthTag()) : result;
}
function stealthScalar(ss, ephemeral, i, receiver) {
  const digest = hash(
    "blake2b512",
    Buffer.from("bth_hybrid_pq_stealth_scalar_v1"),
    bytes(Point.fromHex(ephemeral).multiply(receiver.view)),
    ss,
    le(i, 4),
  );
  return number(digest) % scalarOrder;
}
function ownedTarget(ss, ephemeral, i, receiver = vectorReceiver) {
  return bytes(mul(Point.BASE, stealthScalar(ss, ephemeral, i, receiver)).add(receiver.spend));
}
function commit(amount, blind) {
  return bytes(mul(H, amount).add(mul(Point.BASE, blind)));
}
function encode(c, kem) {
  const ephemeral = bytes(spend.multiply(c.r)),
    target = ownedTarget(kem.sharedKey, ephemeral, c.index);
  const header = cat(
    target,
    ephemeral,
    commit(c.amount, c.blind),
    kem.ciphertext,
  );
  const mode = Buffer.from([c.memo ? 2 : 0]);
  const tail = cat(
    Buffer.from([c.tags.length]),
    ...c.tags,
    le(5, 2),
    le(0, 1),
    le(c.index, 4),
  );
  const ad = cat(le(network, 4), genesis, le(c.index, 4), header, mode, tail);
  const subkey = keys(kem.sharedKey, ephemeral, target, c.index);
  const opening = cat(
    le(0, 8),
    le(c.amount, 8),
    le(c.blind, 32),
    le(c.index, 4),
    le(1, 4),
  );
  const amountBox = crypt(true, subkey("AMOUNT"), ad, opening);
  const memoBox = c.memo
    ? crypt(
        true,
        subkey("MEMO"),
        cat(label("BOTHO_CT1_MEMO_AD"), ad, amountBox),
        c.memo,
      )
    : Buffer.alloc(0);
  return cat(header, amountBox, mode, memoBox, tail);
}
// Read exact offsets from the wire, independently of the encoder's allocation and key values.
function decode(buf, c, receiver = vectorReceiver) {
  let pos = 0;
  function take(n) {
    assert.ok(pos + n <= buf.length);
    const v = buf.subarray(pos, pos + n);
    pos += n;
    return v;
  }
  const target = take(32),
    R = take(32),
    commitment = take(32),
    ct = take(1088),
    header = buf.subarray(0, pos);
  const amountBox = take(72),
    mode = take(1);
  assert.equal(mode[0], c.memo ? 2 : 0);
  const memoBox = mode[0] === 2 ? take(82) : null;
  const start = pos,
    count = take(1)[0];
  assert.equal(count, c.tags.length);
  for (const tag of c.tags) assert.deepEqual(take(45), tag);
  assert.deepEqual(take(7), cat(le(5, 2), le(0, 1), le(c.index, 4)));
  assert.equal(pos, buf.length);
  const ss = crypto.decapsulate(receiver.key, ct),
    subkey = keys(ss, R, target, c.index, receiver);
  assert.deepEqual(target, ownedTarget(ss, R, c.index, receiver));
  const ad = cat(
    le(network, 4),
    genesis,
    le(c.index, 4),
    header,
    mode,
    buf.subarray(start),
  );
  const opening = crypt(false, subkey("AMOUNT"), ad, amountBox);
  assert.equal(opening.length, 56);
  assert.equal(number(opening.subarray(0, 8)), 0n);
  const amount = number(opening.subarray(8, 16)),
    blind = number(opening.subarray(16, 48));
  if (c.amount !== undefined) assert.equal(amount, c.amount);
  assert.ok(blind < scalarOrder);
  assert.deepEqual(commit(amount, blind), commitment);
  if (c.blind !== undefined) assert.equal(blind, c.blind);
  assert.deepEqual(opening.subarray(48), cat(le(c.index, 4), le(1, 4)));
  if (memoBox)
    assert.deepEqual(
      crypt(
        false,
        subkey("MEMO"),
        cat(label("BOTHO_CT1_MEMO_AD"), ad, amountBox),
        memoBox,
      ),
      c.memo,
    );
  const result = { amount, sharedKey: ss, ciphertext: ct };
  if (receiver.subaddressSpend !== undefined) {
    const secret = (receiver.subaddressSpend + stealthScalar(ss, R, c.index, receiver)) % scalarOrder;
    assert.deepEqual(bytes(mul(Point.BASE, secret)), target);
    const base = Point.hashToCurve(hash("blake2b512", Buffer.from("mc_onetime_key_hash_to_point"), target));
    result.image = bytes(mul(base, secret));
  }
  return result;
}
function main() {
  for (const c of cases) {
    const file = path.join(__dirname, "vectors", c.file + ".bin");
    if (process.argv[2] === "--create")
      fs.writeFileSync(
        file,
        encode(c, crypto.encapsulate(crypto.createPublicKey(key))),
        { flag: "wx" },
      );
    const wire = fs.readFileSync(file);
    assert.deepEqual(encode(c, decode(wire, c)), wire);
  }
  if (process.argv[2] === "--wallet-records") {
    const paths = process.argv.slice(3);
    assert.ok(paths.length > 0, "expected one or more portable wallet records");
    const receiver = portableReceiver();
    const profile = {
      index: 15, amount: 2n ** 53n + 7n, tags: [],
      memo: cat(Buffer.from([2, 0]), Buffer.from(Array.from({ length: 64 }, (_, i) => (i * 197 + 43) & 255))),
    };
    for (const file of paths) decode(fs.readFileSync(file), profile, receiver);
    console.log(`Independently recovered ${paths.length} portable wallet records.`);
  } else if (process.argv[2] && process.argv[2] !== "--create")
    decode(fs.readFileSync(process.argv[2]), {
      index: 15,
      amount: cases[1].amount,
      tags: cases[1].tags,
      memo,
    });
  console.log(
    "Verified token-0 generator " +
      bytes(H).toString("hex") +
      ", all three CT1 records and any supplied sender record.",
  );
}

if (require.main === module) main();
module.exports = { decode, portableReceiver };
