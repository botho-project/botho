/**
 * Tests for the React Native Send screen `FeeAboveApproved` consent flow
 * (#2026, follow-up to #2019 / #2001).
 *
 * Exercises the end-to-end app stack (`SendView` + `runInitialSend` /
 * `runConfirmedFeeSend` + `useWalletStore` + `NativeWallet` over a mocked
 * `BothoWallet` Expo native module) across both required flows:
 *   1. `FeeAboveApproved` prompt -> user approves -> `sendTransactionWithMaxFee`
 *      is called with `requiredFee` and the resulting tx hash is displayed.
 *   2. `FeeAboveApproved` prompt -> user declines/cancels -> nothing is sent
 *      (`sendTransactionWithMaxFee` is NOT called) and all form controls remain
 *      usable.
 */

import React from "react";
import { useWalletStore } from "../src/store/walletStore";
import {
  SendView,
  formatPicocreditsToBth,
  parseBthToPicocredits,
  runConfirmedFeeSend,
  runInitialSend,
  type SendPhase,
} from "./send";

const mockSendTransaction = jest.fn();
const mockSendTransactionWithMaxFee = jest.fn();
const mockGetBalance = jest.fn().mockResolvedValue({
  picocredits: "5000000000000",
  formatted: "5.000000 BTH",
  utxoCount: 1,
  syncHeight: 120,
});
const mockGetTransactionHistory = jest.fn().mockResolvedValue([]);

jest.mock("expo", () => ({
  ...jest.requireActual("expo"),
  requireOptionalNativeModule: jest.fn(() => ({
    setNodeUrl: jest.fn().mockResolvedValue(undefined),
    generateWallet: jest.fn(),
    unlockWithMnemonic: jest.fn(),
    lock: jest.fn().mockResolvedValue(true),
    getSessionStatus: jest.fn().mockResolvedValue({ isUnlocked: true }),
    getBalance: (...args: unknown[]) => mockGetBalance(...args),
    getTransactionHistory: (...args: unknown[]) =>
      mockGetTransactionHistory(...args),
    getAddress: jest.fn(),
    sendTransaction: (...args: unknown[]) => mockSendTransaction(...args),
    sendTransactionWithMaxFee: (...args: unknown[]) =>
      mockSendTransactionWithMaxFee(...args),
    requestFaucet: jest.fn(),
    getNodeStatus: jest.fn(),
  })),
}));

jest.mock("expo-router", () => ({
  useRouter: () => ({ back: jest.fn() }),
}));

jest.mock("expo-secure-store", () => ({
  WHEN_UNLOCKED_THIS_DEVICE_ONLY: "WHEN_UNLOCKED_THIS_DEVICE_ONLY",
  setItemAsync: jest.fn().mockResolvedValue(undefined),
  getItemAsync: jest.fn().mockResolvedValue(null),
  deleteItemAsync: jest.fn().mockResolvedValue(undefined),
}));

jest.mock("expo-local-authentication", () => ({
  AuthenticationType: { FINGERPRINT: 1, FACIAL_RECOGNITION: 2 },
  SecurityLevel: { NONE: 0, SECRET: 1, BIOMETRIC: 2, BIOMETRIC_STRONG: 3 },
  hasHardwareAsync: jest.fn().mockResolvedValue(true),
  isEnrolledAsync: jest.fn().mockResolvedValue(true),
  getEnrolledLevelAsync: jest.fn().mockResolvedValue(2),
  supportedAuthenticationTypesAsync: jest.fn().mockResolvedValue([]),
  authenticateAsync: jest.fn().mockResolvedValue({ success: true }),
}));

interface ElementNode {
  type: unknown;
  props: Record<string, unknown>;
}

function isElementNode(node: unknown): node is ElementNode {
  return React.isValidElement(node);
}

/** Recursively find a rendered React element by `testID`. */
function findByTestId(root: unknown, testId: string): ElementNode | null {
  if (!root) return null;
  if (Array.isArray(root)) {
    for (const child of root) {
      const found = findByTestId(child, testId);
      if (found) return found;
    }
    return null;
  }
  if (!isElementNode(root)) return null;
  if (root.props.testID === testId) return root;
  return findByTestId(root.props.children, testId);
}

/** Collect concatenated text content inside a rendered React element. */
function textContent(node: unknown): string {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textContent).join("");
  if (isElementNode(node)) return textContent(node.props.children);
  return "";
}

/**
 * Stateful harness mirroring `SendScreen`'s exact state + handlers while
 * rendering `SendView` after every transition so tests interact exclusively
 * through the rendered UI props (`onChangeText`, `onPress`).
 */
function createSendScreenHarness() {
  let recipient = "";
  let amount = "";
  let phase: SendPhase = { state: "form" };
  const onDone = jest.fn();

  const render = () => {
    const { balance, send, sendWithMaxFee } = useWalletStore.getState();
    return SendView({
      balance,
      recipient,
      amount,
      phase,
      onChangeRecipient: (value: string) => {
        recipient = value;
        if (phase.state === "error" || phase.state === "confirm_fee") {
          phase = { state: "form" };
        }
      },
      onChangeAmount: (value: string) => {
        amount = value;
        if (phase.state === "error" || phase.state === "confirm_fee") {
          phase = { state: "form" };
        }
      },
      onSubmit: async () => {
        const parsed = parseBthToPicocredits(amount);
        if (!recipient.trim() || parsed == null) return;
        phase = { state: "sending" };
        phase = await runInitialSend(
          { send, sendWithMaxFee },
          recipient.trim(),
          parsed
        );
      },
      onConfirmFee: async () => {
        if (phase.state !== "confirm_fee") return;
        const pending = phase;
        phase = { state: "sending" };
        phase = await runConfirmedFeeSend({ send, sendWithMaxFee }, pending);
      },
      onDeclineFee: () => {
        phase = { state: "form" };
      },
      onDone,
    });
  };

  return {
    render,
    getPhase: () => phase,
    onDone,
  };
}

describe("Send screen FeeAboveApproved flow (#2026)", () => {
  const RECIPIENT = "tbotho://2/recipientAddressVector";
  const MIN_FEE = 100_000_000n;
  const REQUIRED_FEE = 2_062_500_076n; // Protocol-10 epoch-0 exit floor resignFee

  beforeEach(() => {
    jest.clearAllMocks();
    useWalletStore.setState({
      isUnlocked: true,
      isLoading: false,
      error: null,
      balance: {
        picocredits: 5_000_000_000_000n,
        formatted: "5.000000 BTH",
        utxoCount: 1,
        syncHeight: 120,
      },
    });
  });

  it("formats picocredits without truncating sub-microBTH fee digits", () => {
    expect(formatPicocreditsToBth(MIN_FEE)).toBe("0.000100 BTH");
    expect(formatPicocreditsToBth(REQUIRED_FEE)).toBe("0.002062500076 BTH");
    expect(formatPicocreditsToBth(1_250_000_000_000n)).toBe("1.250000 BTH");
  });

  it("shows requiredFee next to approvedFee on FeeAboveApproved and calls sendTransactionWithMaxFee on confirm", async () => {
    // 1st native call (`sendTransaction`, capped at MIN_TX_FEE) rejects with
    // UniFFI's FeeAboveApproved error; nothing was submitted yet.
    mockSendTransaction.mockRejectedValueOnce(
      new Error(
        `botho_mobile.MobileWalletError.FeeAboveApproved(requiredFee: ${REQUIRED_FEE}, approvedFee: ${MIN_FEE})`
      )
    );
    mockSendTransactionWithMaxFee.mockResolvedValueOnce(
      "txhash_confirmed_after_approval"
    );

    const harness = createSendScreenHarness();

    // Fill recipient + amount in the rendered form.
    let tree = harness.render();
    (
      findByTestId(tree, "recipient-input")?.props.onChangeText as (
        v: string
      ) => void
    )(RECIPIENT);
    tree = harness.render();
    (
      findByTestId(tree, "amount-input")?.props.onChangeText as (
        v: string
      ) => void
    )("1.25");

    // Tap Send.
    tree = harness.render();
    const sendBtn = findByTestId(tree, "send-submit-button");
    expect(sendBtn?.props.disabled).toBe(false);
    await (sendBtn?.props.onPress as () => Promise<void>)();

    expect(mockSendTransaction).toHaveBeenCalledTimes(1);
    expect(mockSendTransaction).toHaveBeenCalledWith(
      RECIPIENT,
      "1250000000000"
    );
    expect(mockSendTransactionWithMaxFee).not.toHaveBeenCalled();

    // Fee confirmation card is now visible showing BOTH approvedFee and requiredFee.
    tree = harness.render();
    expect(findByTestId(tree, "fee-confirm-card")).not.toBeNull();
    expect(textContent(findByTestId(tree, "fee-approved-value"))).toBe(
      "0.000100 BTH"
    );
    expect(textContent(findByTestId(tree, "fee-required-value"))).toBe(
      "0.002062500076 BTH"
    );
    expect(textContent(findByTestId(tree, "fee-total-value"))).toBe(
      "1.252062500076 BTH"
    );
    // Global store error was not polluted by the consent prompt.
    expect(useWalletStore.getState().error).toBeNull();

    // User taps "Approve Fee & Send".
    const approveBtn = findByTestId(tree, "fee-confirm-approve-button");
    expect(approveBtn?.props.disabled).toBe(false);
    await (approveBtn?.props.onPress as () => Promise<void>)();

    expect(mockSendTransactionWithMaxFee).toHaveBeenCalledTimes(1);
    expect(mockSendTransactionWithMaxFee).toHaveBeenCalledWith(
      RECIPIENT,
      "1250000000000",
      REQUIRED_FEE.toString()
    );

    // Success screen renders the submitted tx hash.
    tree = harness.render();
    expect(textContent(findByTestId(tree, "sent-tx-hash"))).toBe(
      "txhash_confirmed_after_approval"
    );
  });

  it("sends nothing on decline/cancel and leaves form controls usable", async () => {
    mockSendTransaction.mockRejectedValueOnce(
      new Error(`Network fee ${REQUIRED_FEE} exceeds the approved ${MIN_FEE}`)
    );

    const harness = createSendScreenHarness();

    let tree = harness.render();
    (
      findByTestId(tree, "recipient-input")?.props.onChangeText as (
        v: string
      ) => void
    )(RECIPIENT);
    tree = harness.render();
    (
      findByTestId(tree, "amount-input")?.props.onChangeText as (
        v: string
      ) => void
    )("0.5");

    tree = harness.render();
    await (
      findByTestId(tree, "send-submit-button")?.props.onPress as () => Promise<void>
    )();

    tree = harness.render();
    expect(findByTestId(tree, "fee-confirm-card")).not.toBeNull();

    // User taps "Cancel" to decline the higher fee.
    (
      findByTestId(tree, "fee-confirm-cancel-button")?.props.onPress as () => void
    )();

    // Nothing was sent with the higher fee.
    expect(mockSendTransactionWithMaxFee).not.toHaveBeenCalled();
    expect(harness.getPhase()).toEqual({ state: "form" });

    // Controls remain populated, editable, and ready for a new action.
    tree = harness.render();
    expect(findByTestId(tree, "fee-confirm-card")).toBeNull();
    const recipientInput = findByTestId(tree, "recipient-input");
    const amountInput = findByTestId(tree, "amount-input");
    const sendBtn = findByTestId(tree, "send-submit-button");
    expect(recipientInput?.props.value).toBe(RECIPIENT);
    expect(recipientInput?.props.editable).toBe(true);
    expect(amountInput?.props.value).toBe("0.5");
    expect(amountInput?.props.editable).toBe(true);
    expect(sendBtn?.props.disabled).toBe(false);
  });
});
