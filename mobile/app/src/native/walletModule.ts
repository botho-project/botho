/**
 * Native Wallet Module (TypeScript wrapper around the UniFFI rust-bridge).
 *
 * The cryptographic core lives in `mobile/rust-bridge` (the `botho-mobile`
 * crate, merged in #447). UniFFI generates Swift/Kotlin bindings from that
 * crate (see `mobile/app/ios/Generated/` and `mobile/app/android/generated/`).
 *
 * UniFFI does NOT generate the React-Native <-> native glue: a small Expo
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
export interface RawNativeWalletModule {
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
  sendTransactionWithMaxFee(
    toAddress: string,
    amountPicocredits: string,
    maxFeePicocredits: string
  ): Promise<string>;
  requestFaucet(): Promise<RawFaucetResult>;
  getNodeStatus(): Promise<RawNodeStatusInfo>;
}

/** Stable error code for {@link FeeAboveApprovedError} (#2001, #2026). */
export const FEE_ABOVE_APPROVED = "FEE_ABOVE_APPROVED" as const;

/**
 * Thrown when the node's fee floor exceeds the user-approved ceiling
 * (`MobileWalletError::FeeAboveApproved`, #2001 / #2026). Nothing above
 * `approvedFee` was signed and nothing was broadcast; the UI displays
 * `requiredFee` alongside `approvedFee` and retries via
 * `sendTransactionWithMaxFee` only if the user confirms.
 */
export class FeeAboveApprovedError extends Error {
  readonly code = FEE_ABOVE_APPROVED;
  readonly requiredFee: bigint;
  readonly approvedFee: bigint;

  constructor(requiredFee: bigint, approvedFee: bigint) {
    super(
      `Network fee ${requiredFee} exceeds the approved ${approvedFee}`
    );
    this.name = "FeeAboveApprovedError";
    this.requiredFee = requiredFee;
    this.approvedFee = approvedFee;
  }
}

/** True when `error` is a {@link FeeAboveApprovedError} (including across module copies). */
export function isFeeAboveApprovedError(
  error: unknown
): error is FeeAboveApprovedError {
  return (
    error instanceof FeeAboveApprovedError ||
    (typeof error === "object" &&
      error !== null &&
      (error as { code?: unknown }).code === FEE_ABOVE_APPROVED &&
      typeof (error as { requiredFee?: unknown }).requiredFee === "bigint" &&
      typeof (error as { approvedFee?: unknown }).approvedFee === "bigint")
  );
}

function parseFeeField(value: unknown): bigint | null {
  if (typeof value === "bigint") return value >= 0n ? value : null;
  if (typeof value === "number") {
    return Number.isInteger(value) && value >= 0 ? BigInt(value) : null;
  }
  if (typeof value === "string" && /^\d+$/.test(value.trim())) {
    return BigInt(value.trim());
  }
  return null;
}

function extractFeePairFromRecord(
  record: Record<string, unknown>
): [bigint, bigint] | null {
  const req = parseFeeField(record.requiredFee ?? record.required_fee);
  const app = parseFeeField(record.approvedFee ?? record.approved_fee);
  if (req !== null && app !== null) {
    return [req, app];
  }
  return null;
}

/**
 * Normalize any native FFI representation of `MobileWalletError::FeeAboveApproved`
 * (structured Expo coded error, UniFFI Swift `String(reflecting:)`, UniFFI
 * Kotlin `MobileWalletException.FeeAboveApproved`, or Rust `thiserror` Display
 * text) into a typed {@link FeeAboveApprovedError}.
 */
export function parseFeeAboveApprovedError(
  error: unknown
): FeeAboveApprovedError | null {
  if (error instanceof FeeAboveApprovedError) {
    return error;
  }
  if (isFeeAboveApprovedError(error)) {
    const typed = error as { requiredFee: bigint; approvedFee: bigint };
    return new FeeAboveApprovedError(typed.requiredFee, typed.approvedFee);
  }

  let text = "";
  if (typeof error === "string") {
    text = error;
  } else if (typeof error === "object" && error !== null) {
    const obj = error as Record<string, unknown>;
    const tag = String(obj.code ?? obj.type ?? obj.name ?? "");
    const directPair = extractFeePairFromRecord(obj);
    if (
      directPair &&
      (tag === FEE_ABOVE_APPROVED ||
        tag === "FeeAboveApproved" ||
        tag === "FeeAboveApprovedError")
    ) {
      return new FeeAboveApprovedError(directPair[0], directPair[1]);
    }
    for (const nestedKey of ["userInfo", "details", "data"] as const) {
      const nested = obj[nestedKey];
      if (typeof nested === "object" && nested !== null) {
        const nestedPair = extractFeePairFromRecord(
          nested as Record<string, unknown>
        );
        if (nestedPair) {
          return new FeeAboveApprovedError(nestedPair[0], nestedPair[1]);
        }
      }
    }
    if (typeof obj.message === "string") {
      text = obj.message;
    }
  }

  if (!text) return null;

  const patterns = [
    // Rust `thiserror` Display: "Network fee 2062500076 exceeds the approved 100000000"
    /Network fee (\d+) exceeds the approved (\d+)/,
    // UniFFI Swift: "FeeAboveApproved(requiredFee: 2062500076, approvedFee: 100000000)"
    /FeeAboveApproved\(\s*requiredFee:\s*(\d+)\s*,\s*approvedFee:\s*(\d+)\s*\)/,
    // UniFFI Kotlin: "requiredFee=2062500076, approvedFee=100000000"
    /(?:requiredFee|required_fee)=(\d+)\s*,\s*(?:approvedFee|approved_fee)=(\d+)/,
  ];
  for (const pattern of patterns) {
    const match = pattern.exec(text);
    if (match) {
      return new FeeAboveApprovedError(BigInt(match[1]), BigInt(match[2]));
    }
  }

  return null;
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

/**
 * Build a typed, adapted {@link NativeWalletModule} over a raw Expo native
 * module reference. Exported so unit tests can exercise the marshalling and
 * `FeeAboveApproved` error normalization without a linked native binary.
 */
export function createNativeWalletAdapter(
  getRawModule: () => RawNativeWalletModule | null
): NativeWalletModule {
  const getModule = (): RawNativeWalletModule => {
    const mod = getRawModule();
    if (mod == null) {
      throw new NativeModuleUnavailableError();
    }
    return mod;
  };

  return {
    async setNodeUrl(url: string): Promise<void> {
      return getModule().setNodeUrl(url);
    },

    async generateWallet(): Promise<string> {
      return getModule().generateWallet();
    },

    async unlockWithMnemonic(mnemonic: string): Promise<WalletAddress> {
      return getModule().unlockWithMnemonic(mnemonic);
    },

    async lock(): Promise<boolean> {
      return getModule().lock();
    },

    async getSessionStatus(): Promise<SessionStatus> {
      return adaptSession(await getModule().getSessionStatus());
    },

    async getBalance(): Promise<WalletBalance> {
      return adaptBalance(await getModule().getBalance());
    },

    async getTransactionHistory(
      limit: number,
      offset: number
    ): Promise<TransactionEntry[]> {
      const raw = await getModule().getTransactionHistory(limit, offset);
      return raw.map(adaptTransaction);
    },

    async getAddress(): Promise<WalletAddress> {
      return getModule().getAddress();
    },

    async sendTransaction(
      toAddress: string,
      amountPicocredits: bigint
    ): Promise<string> {
      // Marshal the amount as a decimal string to preserve full u64 precision
      // across the JS bridge.
      try {
        return await getModule().sendTransaction(
          toAddress,
          amountPicocredits.toString()
        );
      } catch (error) {
        const feeErr = parseFeeAboveApprovedError(error);
        if (feeErr) throw feeErr;
        throw error;
      }
    },

    async sendTransactionWithMaxFee(
      toAddress: string,
      amountPicocredits: bigint,
      maxFeePicocredits: bigint
    ): Promise<string> {
      try {
        return await getModule().sendTransactionWithMaxFee(
          toAddress,
          amountPicocredits.toString(),
          maxFeePicocredits.toString()
        );
      } catch (error) {
        const feeErr = parseFeeAboveApprovedError(error);
        if (feeErr) throw feeErr;
        throw error;
      }
    },

    async requestFaucet(): Promise<FaucetResult> {
      return adaptFaucet(await getModule().requestFaucet());
    },

    async getNodeStatus(): Promise<NodeStatusInfo> {
      return adaptNodeStatus(await getModule().getNodeStatus());
    },
  };
}

/**
 * Typed, adapted view of the rust-bridge wallet. Every method calls the real
 * UniFFI surface; numeric marshalling is normalized to the app's TS types.
 */
export const NativeWallet: NativeWalletModule = createNativeWalletAdapter(
  () => native
);
