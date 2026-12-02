import { afterEach, describe, expect, it } from 'vitest'

import {
  buildSendTransaction,
  resetSigner,
  setSigner,
  type BuildSendParams,
  type SignRequest,
  type WasmSigner,
} from '../src/index'

const INPUT_KEY = 'a'.repeat(64)
const DECOY_KEY = 'c'.repeat(64)
const PUB_KEY = 'b'.repeat(64)
const KEM_PUBLIC = 'ee'.repeat(1184)

/**
 * A fake {@link WasmSigner} that returns a fixed owned output as spendable and
 * records the last `buildAndSign` request. Ring size is 2 so a single decoy
 * suffices.
 */
function fakeSigner(): { signer: WasmSigner; lastRequest: () => SignRequest | null } {
  let captured: SignRequest | null = null
  const owned = {
    targetKey: INPUT_KEY,
    publicKey: PUB_KEY,
    amount: 1_000_000_000_000n,
    subaddressIndex: 0n,
  }
  const signer = {
    ringSize: () => 2,
    minFee: () => 100_000_000n,
    scanOwnedOutputs: () => [owned],
    computeOwnedOutputKeyImages: () => [{ ...owned, keyImage: 'ff'.repeat(32) }],
    buildCappedTransfer: (request: SignRequest) => {
      captured = request
      return { status: 'signed', fee: BigInt(request.fee), txHex: 'deadbeef', quoteHex: '0000' }
    },
    derivePqPublicKeysFromSeed: () => ({ kemPublicKey: '', dsaPublicKey: '' }),
    deriveAddressFromSeed: () => '',
  } as unknown as WasmSigner
  return { signer, lastRequest: () => captured }
}

function params(bridgeDepositMemo?: string): BuildSendParams {
  return {
    keys: { spendPrivateKey: '11'.repeat(32), viewPrivateKey: '22'.repeat(32) },
    recipient: {
      spend_public_key: '33'.repeat(32),
      view_public_key: '44'.repeat(32),
      kem_public_key: KEM_PUBLIC,
    },
    senderKemPublicKey: KEM_PUBLIC,
    amount: 500_000_000_000n,
    fee: 100_000_000n,
    bridgeDepositMemo,
    rpc: {
      getChainHeight: async () => 100,
      getOutputs: async () => [
        // Block heights are required for age-band decoy selection (#1693).
        { targetKey: INPUT_KEY, publicKey: PUB_KEY, amount: 1_000_000_000_000n, height: 50 },
        { targetKey: DECOY_KEY, publicKey: PUB_KEY, amount: 1_000_000_000_000n, height: 50 },
      ],
      areKeyImagesSpent: async (keyImages) =>
        keyImages.map((keyImage) => ({
          keyImage,
          spent: false,
          spentHeight: null,
          pending: false,
        })),
    },
  }
}


describe('legacy lottery payout exclusion', () => {
  afterEach(() => resetSigner())

  it('does not select a payout-only alias as a decoy', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [ordinary[0],
      { ...ordinary[1], targetKey: 'd'.repeat(64), lottery: true }, ordinary[1]]
    await buildSendTransaction(request)
    expect(lastRequest()?.inputs[0].decoys.map((decoy) => decoy.target_key)).toEqual([DECOY_KEY])
  })

  it('reports insufficient decoys without counting legacy payouts', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [ordinary[0], { ...ordinary[1], lottery: true }]
    await expect(buildSendTransaction(request)).rejects.toThrow('Not enough decoys')
    expect(lastRequest()).toBeNull()
  })

  it('explicitly rejects a selected legacy payout before signing', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [{ ...ordinary[0], lottery: true }, ordinary[1]]
    await expect(buildSendTransaction(request)).rejects.toThrow('Legacy lottery payouts')
    expect(lastRequest()).toBeNull()
  })

  it('selects ordinary funds when a larger owned payout is also present', async () => {
    const { signer, lastRequest } = fakeSigner()
    const ordinary = signer.scanOwnedOutputs({ spendPrivateKey: '', viewPrivateKey: '', outputs: [] })[0]
    const payout = { ...ordinary, targetKey: 'd'.repeat(64), amount: 2_000_000_000_000n, outputIndex: 1 }
    signer.scanOwnedOutputs = () => [payout, ordinary]
    signer.computeOwnedOutputKeyImages = () => [payout, ordinary].map((output, i) => ({ ...output, keyImage: String(i).repeat(64) }))
    setSigner(signer)
    const request = params()
    const candidates = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [{ ...payout, lottery: true }, ...candidates]
    await buildSendTransaction(request)
    expect(lastRequest()?.inputs.map((input) => input.target_key)).toEqual([INPUT_KEY])
  })

  it('allows the original winner when an alias has the same key but a different amount', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...ordinary,
      { ...ordinary[0], amount: 20_000_000n, outputIndex: 1, lottery: true }]
    await buildSendTransaction(request)
    expect(lastRequest()).not.toBeNull()
  })
  it('keeps the original decoy envelope when an unflagged equal-target alias follows', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...ordinary, { ...ordinary[1], amount: 20n }]
    await buildSendTransaction(request)
    expect(lastRequest()?.inputs[0].decoys).toEqual([{
      target_key: DECOY_KEY, public_key: PUB_KEY, amount: 1_000_000_000_000n,
    }])
  })

  it('does not count repeated targets toward the minimum decoy count', async () => {
    const { signer, lastRequest } = fakeSigner()
    signer.ringSize = () => 3
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...ordinary, { ...ordinary[1] }]
    await expect(buildSendTransaction(request)).rejects.toThrow('Not enough decoys')
    expect(lastRequest()).toBeNull()
  })

  it('rejects an owned unflagged alias with a different amount', async () => {
    const { signer, lastRequest } = fakeSigner()
    const ordinary = signer.scanOwnedOutputs({ spendPrivateKey: '', viewPrivateKey: '', outputs: [] })[0]
    const alias = { ...ordinary, amount: 2_000_000_000_000n }
    signer.scanOwnedOutputs = () => [alias]
    signer.computeOwnedOutputKeyImages = () => [{ ...alias, keyImage: 'ff'.repeat(32) }]
    setSigner(signer)
    const request = params()
    const candidates = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...candidates, alias]
    await expect(buildSendTransaction(request)).rejects.toThrow('Legacy lottery payouts')
    expect(lastRequest()).toBeNull()
  })

})


const V2_KEY = 'e'.repeat(64)
const V2_CONTEXT = { version: 2, baseIndex: 3, tweak: '4b'.repeat(32), ordinal: 0, height: 17 }

describe('V2 lottery payout spending (#1645)', () => {
  afterEach(() => resetSigner())

  /** A fake signer whose scan reports an owned V2 payout (plus the ordinary output). */
  function v2Signer(payoutContext = V2_CONTEXT) {
    const { signer, lastRequest } = fakeSigner()
    const ordinary = signer.scanOwnedOutputs({ spendPrivateKey: '', viewPrivateKey: '', outputs: [] })[0]
    const payout = {
      ...ordinary,
      targetKey: V2_KEY,
      amount: 2_000_000_000_000n,
      outputIndex: 3,
      lotteryContext: payoutContext,
    }
    signer.scanOwnedOutputs = () => [ordinary, payout]
    signer.computeOwnedOutputKeyImages = () =>
      [ordinary, payout].map((output, i) => ({ ...output, keyImage: String(i).repeat(64) }))
    return { signer, lastRequest, payout }
  }

  function v2Row() {
    return {
      targetKey: V2_KEY,
      publicKey: PUB_KEY,
      amount: 2_000_000_000_000n,
      outputIndex: 3,
      cryptoOutputIndex: 3,
      lottery: true,
      lotteryContext: V2_CONTEXT,
      winnerOutpoint: `${'07'.repeat(32)}:3`,
      clusterTags: [] as Array<[number, number]>,
      height: 50,
    }
  }

  it('selects a discovered V2 payout as an input and threads its context to the signer', async () => {
    const { signer, lastRequest } = v2Signer()
    setSigner(signer)
    const request = params()
    request.amount = 1_500_000_000_000n
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...ordinary, v2Row()]
    const result = await buildSendTransaction(request)
    const inputs = lastRequest()?.inputs ?? []
    expect(inputs.map((input) => input.target_key)).toEqual([V2_KEY])
    expect(inputs[0].lottery_context).toEqual(V2_CONTEXT)
    expect(inputs[0].output_index).toBe(3)
    expect(result.inputs[0].lotteryContext).toEqual(V2_CONTEXT)
  })

  it('keeps V2 payouts out of the decoy set', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [ordinary[0], v2Row(), ordinary[1]]
    await buildSendTransaction(request)
    expect(lastRequest()?.inputs[0].decoys.map((decoy) => decoy.target_key)).toEqual([DECOY_KEY])
  })

  it('does not count V2 payouts toward the minimum decoy count', async () => {
    const { signer, lastRequest } = fakeSigner()
    setSigner(signer)
    const request = params()
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [ordinary[0], v2Row()]
    await expect(buildSendTransaction(request)).rejects.toThrow('Not enough decoys')
    expect(lastRequest()).toBeNull()
  })

  it('rejects an owned payout whose context disagrees with the chain row', async () => {
    const { signer, lastRequest } = v2Signer({ ...V2_CONTEXT, baseIndex: 4 })
    setSigner(signer)
    const request = params()
    request.amount = 1_500_000_000_000n
    const ordinary = await request.rpc.getOutputs(0, 100)
    request.rpc.getOutputs = async () => [...ordinary, v2Row()]
    await expect(buildSendTransaction(request)).rejects.toThrow()
    expect(lastRequest()).toBeNull()
  })

  it('still excludes a context-less (legacy) payout with the same shape', async () => {
    const { signer, lastRequest } = v2Signer()
    setSigner(signer)
    const request = params()
    request.amount = 1_500_000_000_000n
    const ordinary = await request.rpc.getOutputs(0, 100)
    const { lotteryContext: _dropped, ...legacy } = v2Row()
    request.rpc.getOutputs = async () => [...ordinary, legacy]
    await expect(buildSendTransaction(request)).rejects.toThrow('Legacy lottery payouts')
    expect(lastRequest()).toBeNull()
  })
})
