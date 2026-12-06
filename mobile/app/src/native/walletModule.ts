/**
 * Native Wallet Module (TypeScript wrapper around the UniFFI rust-bridge).
 *
 * The cryptographic core lives in `mobile/rust-bridge` (the `botho-mobile`
 * crate, merged in #447). UniFFI generates Swift/Kotlin bindings from that
 * crate (see `mobile/app/modules/botho-wallet/`).
 *
 * UniFFI does NOT generate the React-Native <-> native glue: the Expo
 * native module re-exposes the generated `MobileWallet` object to JS. This file
 * is the single typed entry point the rest of the app uses; it:
 *
 *   1. Resolves that native module (`BothoWallet`) if it has been linked into
 *      the build (a custom dev client / prebuild — NOT Expo Go).
 *   2. Adapts the FFI value shapes to the app's TS types — in particular it
 *      converts the 64-bit integer fields (which the native bridge marshals as
 *      decimal strings to avoid JS `number` precision loss) into `bigint`.
 *   3. Surfaces a clear, actionable error if the native module is missing, so
 *      UI development in Expo Go still runs and the failure mode is obvious.
 *
 * See `mobile/NATIVE_INTEGRATION.md` for the exact native-link / prebuild step
 * that wires this module on a device or simulator.
 */

// `requireOptionalNativeModule` is re-exported from the `expo` package (SDK
// 52+); installing `expo-modules-core` directly is flagged by expo-doctor.
import { requireOptionalNativeModule } from "expo";
import type {
  WalletAddress,
  WalletBalance,
  TransactionEntry,
  SessionStatus,
  FaucetResult,
  NodeStatusInfo,
  NativeWalletModule,
  CtPaymentReceipt,
  CtPaymentStatus,
} from "../types/wallet";

/**
 * Raw shape of the values returned by the native bridge.
 *
 * 64-bit integers cross the JS bridge as decimal strings (or, defensively, as
 * `number`/`bigint` depending on the native runtime) — never as raw JS numbers
 * for amounts, which would silently lose precision above 2^53. The adapters
 * below normalize these.
 */
type Numeric = string | number | bigint;

interface RawWalletBalance {
  picocredits: Numeric;
  formatted: string;
  utxoCount: Numeric;
  syncHeight: Numeric;
}

interface RawTransactionEntry {
  txHash: string;
  amount: Numeric;
  blockHeight: Numeric;
  timestamp: Numeric;
  direction: string;
  counterparty?: string | null;
}

interface RawSessionStatus {
  isUnlocked: boolean;
  address?: WalletAddress | null;
  expiresInSeconds?: Numeric | null;
}

interface RawFaucetResult {
  success: boolean;
  txHash: string;
  amount: Numeric;
  amountFormatted: string;
  message: string;
}

interface RawNodeStatusInfo {
  version: string;
  network: string;
  chainHeight: Numeric;
  syncStatus: string;
  peerCount: Numeric;
}

/**
 * The native module surface. A single long-lived `MobileWallet` instance lives
 * in native memory (it holds the in-session keys); the bridge exposes its
 * methods as module functions operating on that singleton.
 */
type SendResult =
  | { status: "sent"; txHash: string }
  | { status: "feeAboveApproved"; requiredFee: string; approvedFee: string };

export class FeeAboveApprovedError extends Error {
  constructor(readonly requiredFee: bigint, readonly approvedFee: bigint) {
    super("A higher network fee needs your approval.");
  }
}

interface RawNativeWalletModule {
  confidentialCheckout?: boolean;
  confidentialReceiptEndpoint?: string;
  reviewConfidentialCheckout(recipient: string, amount: string): Promise<string>;
  submitConfidentialCheckout(id: string): Promise<string>;
  cancelConfidentialCheckout(id: string): Promise<void>;
  latestCt1Payment(): Promise<string | null>;
  refreshCt1Payment(txHash: string, walletRpcUrl: string): Promise<string>;
  setNodeUrl(url: string): Promise<void>;
  generateWallet(): Promise<string>;
  unlockWithMnemonic(mnemonic: string): Promise<WalletAddress>;
  lock(): Promise<boolean>;
  getSessionStatus(): Promise<RawSessionStatus>;
  getBalance(): Promise<RawWalletBalance>;
  getTransactionHistory(
    limit: number,
    offset: number
  ): Promise<RawTransactionEntry[]>;
  getAddress(): Promise<WalletAddress>;
  sendTransaction(toAddress: string, amountPicocredits: string): Promise<string>;
  sendWithFeeApproval(toAddress: string, amount: string, maximumFee: string): Promise<SendResult>;
  requestFaucet(): Promise<RawFaucetResult>;
  getNodeStatus(): Promise<RawNodeStatusInfo>;
  probeNodeStatus(url: string): Promise<RawNodeStatusInfo>;
}

/** Native module name registered by the Expo native module (iOS + Android). */
const NATIVE_MODULE_NAME = "BothoWallet";

/**
 * Resolve the native module if present. `null` in Expo Go or any build where
 * the rust-bridge native module has not been linked.
 */
const native = requireOptionalNativeModule<RawNativeWalletModule>(
  NATIVE_MODULE_NAME
);

/** True when the native rust-bridge is linked into this build. */
export function isNativeWalletAvailable(): boolean {
  return native != null;
}

class NativeModuleUnavailableError extends Error {
  constructor() {
    super(
      `Native wallet module "${NATIVE_MODULE_NAME}" is not available. ` +
        "The rust-bridge must be compiled and linked into a custom dev client " +
        "(it is not present in Expo Go). See mobile/NATIVE_INTEGRATION.md."
    );
    this.name = "NativeModuleUnavailableError";
  }
}

function requireNative(): RawNativeWalletModule {
  if (native == null) {
    throw new NativeModuleUnavailableError();
  }
  return native;
}

/** Convert an FFI numeric (string | number | bigint) to `bigint`. */
function toBigInt(value: Numeric): bigint {
  if (typeof value === "bigint") return value;
  if (typeof value === "number") return BigInt(Math.trunc(value));
  return BigInt(value);
}

/** Convert an FFI numeric to a JS `number` (for small, in-range fields). */
function toNumber(value: Numeric): number {
  if (typeof value === "number") return value;
  return Number(value);
}

function adaptBalance(raw: RawWalletBalance): WalletBalance {
  return {
    picocredits: toBigInt(raw.picocredits),
    formatted: raw.formatted,
    utxoCount: toNumber(raw.utxoCount),
    syncHeight: toNumber(raw.syncHeight),
  };
}

function adaptTransaction(raw: RawTransactionEntry): TransactionEntry {
  const direction = raw.direction === "send" ? "send" : "receive";
  return {
    txHash: raw.txHash,
    amount: toBigInt(raw.amount),
    blockHeight: toNumber(raw.blockHeight),
    timestamp: toNumber(raw.timestamp),
    direction,
    counterparty: raw.counterparty ?? undefined,
  };
}

function adaptSession(raw: RawSessionStatus): SessionStatus {
  return {
    isUnlocked: raw.isUnlocked,
    address: raw.address ?? undefined,
    expiresInSeconds:
      raw.expiresInSeconds == null ? undefined : toNumber(raw.expiresInSeconds),
  };
}

function adaptFaucet(raw: RawFaucetResult): FaucetResult {
  return {
    success: raw.success,
    txHash: raw.txHash,
    amount: toBigInt(raw.amount),
    amountFormatted: raw.amountFormatted,
    message: raw.message,
  };
}

function adaptNodeStatus(raw: RawNodeStatusInfo): NodeStatusInfo {
  return {
    version: raw.version,
    network: raw.network,
    chainHeight: toNumber(raw.chainHeight),
    syncStatus: raw.syncStatus,
    peerCount: toNumber(raw.peerCount),
  };
}

function ctPaymentStatus(value: unknown): CtPaymentStatus {
  if (value === "pending" || value === "confirmed" || value === "excluded") return value;
  throw new Error("Invalid saved payment status.");
}

/**
 * Typed, adapted view of the rust-bridge wallet. Every method calls the real
 * UniFFI surface; numeric marshalling is normalized to the app's TS types.
 */
export const NativeWallet: NativeWalletModule = {
  get confidentialCheckout() { return native?.confidentialCheckout === true; },
  get confidentialReceiptEndpoint() { return native?.confidentialReceiptEndpoint; },
  async reviewConfidentialCheckout(recipient, amount) {
    const { approvalId, terms, feeWindow } = JSON.parse(await requireNative().reviewConfidentialCheckout(recipient, amount.toString()));
    if (typeof approvalId !== "string" || !/^[0-9a-f]{64}$/.test(approvalId)
        || terms.recipient !== recipient || terms.amountPicocredits !== amount.toString()
        || typeof terms.feePicocredits !== "string" || !/^\d+$/.test(terms.feePicocredits)
        || typeof terms.changePicocredits !== "string" || !/^\d+$/.test(terms.changePicocredits)) {
      throw new Error("Invalid confidential payment review.");
    }
    const price = { approvalId, recipient, amount, fee: BigInt(terms.feePicocredits), change: BigInt(terms.changePicocredits) };
    if (feeWindow === undefined) return price;
    const decimal = (value: unknown): value is string => typeof value === "string" && /^\d+$/.test(value);
    if (!feeWindow || !decimal(feeWindow.sameFeeThroughSpendHeight) ||
        !decimal(feeWindow.projectedThroughSpendHeight) || !decimal(terms.height) ||
        !decimal(terms.lastSpendHeight) ||
        (feeWindow.nextFeePicocredits !== null && !decimal(feeWindow.nextFeePicocredits))) {
      throw new Error("Invalid confidential fee projection.");
    }
    const through = BigInt(feeWindow.sameFeeThroughSpendHeight);
    const projectedThrough = BigInt(feeWindow.projectedThroughSpendHeight);
    const nextFee = feeWindow.nextFeePicocredits === null ? null : BigInt(feeWindow.nextFeePicocredits);
    if (through <= BigInt(terms.height) || through > projectedThrough ||
        projectedThrough > BigInt(terms.lastSpendHeight) || (nextFee !== null && through === projectedThrough)) {
      throw new Error("Invalid confidential fee projection.");
    }
    return { ...price, feeWindow: { through, nextFee } };
  },
  async submitConfidentialCheckout(id) {
    const { txHash, status } = JSON.parse(await requireNative().submitConfidentialCheckout(id));
    if (typeof txHash !== "string" || !/^[0-9a-f]{64}$/.test(txHash)) throw new Error("Invalid confidential receipt.");
    return { txHash, status: ctPaymentStatus(status) };
  },
  cancelConfidentialCheckout(id) { return requireNative().cancelConfidentialCheckout(id); },
  async latestCt1Payment(): Promise<CtPaymentReceipt | null> {
    const raw = await requireNative().latestCt1Payment();
    if (raw === null) return null;
    const entry = JSON.parse(raw);
    const { txHash, parentHeight } = entry?.receipt ?? {};
    if (typeof txHash !== "string" || !/^[0-9a-f]{64}$/.test(txHash) ||
        typeof parentHeight !== "string" || !/^[0-9]+$/.test(parentHeight)) {
      throw new Error("Invalid saved payment receipt.");
    }
    return { txHash, parentHeight, status: ctPaymentStatus(entry.status) };
  },
  async refreshCt1Payment(txHash, walletRpcUrl) {
    return ctPaymentStatus(await requireNative().refreshCt1Payment(txHash, walletRpcUrl));
  },

  async setNodeUrl(url: string): Promise<void> {
    return requireNative().setNodeUrl(url);
  },

  async generateWallet(): Promise<string> {
    return requireNative().generateWallet();
  },

  async unlockWithMnemonic(mnemonic: string): Promise<WalletAddress> {
    return requireNative().unlockWithMnemonic(mnemonic);
  },

  async lock(): Promise<boolean> {
    return requireNative().lock();
  },

  async getSessionStatus(): Promise<SessionStatus> {
    return adaptSession(await requireNative().getSessionStatus());
  },

  async getBalance(): Promise<WalletBalance> {
    return adaptBalance(await requireNative().getBalance());
  },

  async getTransactionHistory(
    limit: number,
    offset: number
  ): Promise<TransactionEntry[]> {
    const raw = await requireNative().getTransactionHistory(limit, offset);
    return raw.map(adaptTransaction);
  },

  async getAddress(): Promise<WalletAddress> {
    return requireNative().getAddress();
  },

  async sendTransaction(
    toAddress: string,
    amountPicocredits: bigint,
    maximumFee?: bigint
  ): Promise<string> {
    const bridge = requireNative();
    const amount = amountPicocredits.toString();
    if (maximumFee === undefined) return bridge.sendTransaction(toAddress, amount);
    const result = await bridge.sendWithFeeApproval(toAddress, amount, maximumFee.toString());
    if (result.status === "sent" && result.txHash) return result.txHash;
    if (result.status === "feeAboveApproved" && result.approvedFee === maximumFee.toString()
        && typeof result.requiredFee === "string" && /^[1-9]\d{0,19}$/.test(result.requiredFee)) {
      const required = BigInt(result.requiredFee);
      if (required > maximumFee && required <= 0xffff_ffff_ffff_ffffn) {
        throw new FeeAboveApprovedError(required, maximumFee);
      }
    }
    throw new Error("The wallet returned an invalid fee or transaction receipt.");
  },

  async requestFaucet(): Promise<FaucetResult> {
    return adaptFaucet(await requireNative().requestFaucet());
  },

  async getNodeStatus(): Promise<NodeStatusInfo> {
    return adaptNodeStatus(await requireNative().getNodeStatus());
  },

  async probeNodeStatus(url: string): Promise<NodeStatusInfo> {
    return adaptNodeStatus(await requireNative().probeNodeStatus(url));
  },
};
