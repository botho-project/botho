/**
 * Tests for the typed native wallet bridge wrapper (`walletModule.ts`),
 * focusing on `sendTransaction`, `sendTransactionWithMaxFee`, and normalization
 * of `MobileWalletError::FeeAboveApproved` across iOS (UniFFI Swift), Android
 * (UniFFI Kotlin), Rust `thiserror` Display strings, and structured Expo coded
 * errors (#2026).
 */

import {
  createNativeWalletAdapter,
  FeeAboveApprovedError,
  FEE_ABOVE_APPROVED,
  isFeeAboveApprovedError,
  parseFeeAboveApprovedError,
  type RawNativeWalletModule,
} from "./walletModule";

function makeRawMock(
  overrides: Partial<RawNativeWalletModule> = {}
): jest.Mocked<RawNativeWalletModule> {
  return {
    setNodeUrl: jest.fn().mockResolvedValue(undefined),
    generateWallet: jest.fn().mockResolvedValue("abandon ".repeat(23) + "art"),
    unlockWithMnemonic: jest.fn().mockResolvedValue({
      viewPublicKey: "11".repeat(32),
      spendPublicKey: "22".repeat(32),
      display: "tbotho://2/test",
    }),
    lock: jest.fn().mockResolvedValue(true),
    getSessionStatus: jest.fn().mockResolvedValue({ isUnlocked: true }),
    getBalance: jest.fn().mockResolvedValue({
      picocredits: "5000000000000",
      formatted: "5.000000 BTH",
      utxoCount: 1,
      syncHeight: 100,
    }),
    getTransactionHistory: jest.fn().mockResolvedValue([]),
    getAddress: jest.fn().mockResolvedValue({
      viewPublicKey: "11".repeat(32),
      spendPublicKey: "22".repeat(32),
      display: "tbotho://2/test",
    }),
    sendTransaction: jest.fn().mockResolvedValue("tx-default"),
    sendTransactionWithMaxFee: jest.fn().mockResolvedValue("tx-max-fee"),
    requestFaucet: jest.fn().mockResolvedValue({
      success: true,
      txHash: "faucet-tx",
      amount: "10000000000000",
      amountFormatted: "10.000000 BTH",
      message: "",
    }),
    getNodeStatus: jest.fn().mockResolvedValue({
      version: "0.6.0",
      network: "botho-testnet",
      chainHeight: "100",
      syncStatus: "synced",
      peerCount: 4,
    }),
    ...overrides,
  } as jest.Mocked<RawNativeWalletModule>;
}

describe("parseFeeAboveApprovedError", () => {
  const REQUIRED = 2_062_500_076n;
  const APPROVED = 100_000_000n;

  it("parses Rust thiserror Display messages", () => {
    const err = new Error(
      `Network fee ${REQUIRED} exceeds the approved ${APPROVED}`
    );
    const parsed = parseFeeAboveApprovedError(err);
    expect(parsed).toBeInstanceOf(FeeAboveApprovedError);
    expect(isFeeAboveApprovedError(parsed)).toBe(true);
    expect(parsed?.code).toBe(FEE_ABOVE_APPROVED);
    expect(parsed?.requiredFee).toBe(REQUIRED);
    expect(parsed?.approvedFee).toBe(APPROVED);
  });

  it("parses UniFFI Swift String(reflecting:) error descriptions", () => {
    const err = new Error(
      `botho_mobile.MobileWalletError.FeeAboveApproved(requiredFee: ${REQUIRED}, approvedFee: ${APPROVED})`
    );
    const parsed = parseFeeAboveApprovedError(err);
    expect(parsed?.requiredFee).toBe(REQUIRED);
    expect(parsed?.approvedFee).toBe(APPROVED);
  });

  it("parses UniFFI Kotlin MobileWalletException.FeeAboveApproved messages", () => {
    const err = new Error(
      `Call to function 'BothoWallet.sendTransaction' has been rejected.\n→ Caused by: uniffi.botho_mobile.MobileWalletException$FeeAboveApproved: requiredFee=${REQUIRED}, approvedFee=${APPROVED}`
    );
    const parsed = parseFeeAboveApprovedError(err);
    expect(parsed?.requiredFee).toBe(REQUIRED);
    expect(parsed?.approvedFee).toBe(APPROVED);
  });

  it("parses structured Expo coded errors with decimal u64 strings", () => {
    const structured = Object.assign(new Error("fee too high"), {
      code: "FeeAboveApproved",
      requiredFee: "18446744073709551615",
      approvedFee: "100000000",
    });
    const parsed = parseFeeAboveApprovedError(structured);
    expect(parsed?.requiredFee).toBe(18446744073709551615n);
    expect(parsed?.approvedFee).toBe(100_000_000n);
  });

  it("returns null for unrelated errors", () => {
    expect(parseFeeAboveApprovedError(new Error("Insufficient funds"))).toBeNull();
    expect(parseFeeAboveApprovedError(null)).toBeNull();
  });
});

describe("createNativeWalletAdapter send marshalling", () => {
  it("marshals u64 amounts and maxFee as decimal strings and normalizes FeeAboveApproved", async () => {
    const raw = makeRawMock({
      sendTransaction: jest
        .fn()
        .mockRejectedValueOnce(
          new Error("Network fee 2062500076 exceeds the approved 100000000")
        ),
      sendTransactionWithMaxFee: jest.fn().mockResolvedValueOnce("abc123hash"),
    });
    const adapter = createNativeWalletAdapter(() => raw);

    await expect(
      adapter.sendTransaction("tbotho://2/recipient", 1_500_000_000_000n)
    ).rejects.toMatchObject({
      code: FEE_ABOVE_APPROVED,
      requiredFee: 2_062_500_076n,
      approvedFee: 100_000_000n,
    });
    expect(raw.sendTransaction).toHaveBeenCalledWith(
      "tbotho://2/recipient",
      "1500000000000"
    );

    const txHash = await adapter.sendTransactionWithMaxFee(
      "tbotho://2/recipient",
      1_500_000_000_000n,
      2_062_500_076n
    );
    expect(txHash).toBe("abc123hash");
    expect(raw.sendTransactionWithMaxFee).toHaveBeenCalledWith(
      "tbotho://2/recipient",
      "1500000000000",
      "2062500076"
    );
  });
});
