/**
 * Send Screen
 *
 * Builds + submits a transfer via the bridge's `send_transaction` (capped at
 * `MIN_TX_FEE`). When a Protocol-10 spend requires a higher network fee (e.g.
 * class-exit charge or input import floor, #2001 / #2026), the bridge stops
 * before signing above the approved fee and throws `FeeAboveApprovedError`.
 *
 * The screen then displays `requiredFee` clearly alongside `approvedFee` and
 * prompts the user to confirm or cancel:
 * - On confirm: calls `sendWithMaxFee(recipient, amount, requiredFee)`
 *   (`MobileWallet::send_transaction_with_max_fee`).
 * - On cancel/decline: sends nothing and returns to the editable form with all
 *   controls usable.
 */

import { useState } from "react";
import {
  View,
  Text,
  TextInput,
  StyleSheet,
  TouchableOpacity,
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  ScrollView,
} from "react-native";
import { useRouter } from "expo-router";
import { useWalletStore } from "../src/store/walletStore";
import { isFeeAboveApprovedError } from "../src/native/walletModule";
import type { WalletBalance } from "../src/types/wallet";

/** 1 BTH = 1e12 picocredits. */
export const PICOCREDITS_PER_BTH = 1_000_000_000_000n;

/** Maximum consecutive fee re-confirmations for one send attempt. */
export const MAX_FEE_RECONFIRMS = 3;

/**
 * Parse a decimal BTH string into picocredits (bigint). Returns null if the
 * input is not a valid positive amount with at most 12 decimal places.
 */
export function parseBthToPicocredits(input: string): bigint | null {
  const trimmed = input.trim();
  if (!/^\d*\.?\d*$/.test(trimmed) || trimmed === "" || trimmed === ".") {
    return null;
  }
  const [wholePart, fracPartRaw = ""] = trimmed.split(".");
  if (fracPartRaw.length > 12) return null;
  const fracPart = fracPartRaw.padEnd(12, "0");
  const whole = BigInt(wholePart || "0");
  const frac = BigInt(fracPart || "0");
  const total = whole * PICOCREDITS_PER_BTH + frac;
  if (total <= 0n) return null;
  return total;
}

/**
 * Format an exact picocredit amount as BTH with at least 6 decimal places and
 * up to 12 when sub-microBTH digits are non-zero (never truncates non-zero
 * picocredits on fee-consent prompts).
 */
export function formatPicocreditsToBth(picocredits: bigint): string {
  const safe = picocredits < 0n ? 0n : picocredits;
  const whole = safe / PICOCREDITS_PER_BTH;
  const fracFull = (safe % PICOCREDITS_PER_BTH).toString().padStart(12, "0");
  const trimmedFrac = fracFull.replace(/0+$/, "");
  const frac =
    trimmedFrac.length <= 6 ? trimmedFrac.padEnd(6, "0") : trimmedFrac;
  return `${whole.toString()}.${frac} BTH`;
}

export type SendPhase =
  | { state: "form" }
  | { state: "sending" }
  | {
      state: "confirm_fee";
      recipient: string;
      amountPicocredits: bigint;
      requiredFee: bigint;
      approvedFee: bigint;
      reconfirmCount: number;
    }
  | { state: "sent"; txHash: string }
  | { state: "error"; message: string };

export interface SendExecutor {
  send: (toAddress: string, amountPicocredits: bigint) => Promise<string>;
  sendWithMaxFee: (
    toAddress: string,
    amountPicocredits: bigint,
    maxFeePicocredits: bigint
  ) => Promise<string>;
}

/**
 * Execute an initial send attempt (capped at `MIN_TX_FEE`), returning the next
 * {@link SendPhase}: `"sent"` on settlement, `"confirm_fee"` on
 * `FeeAboveApproved`, or `"error"` on any other failure.
 */
export async function runInitialSend(
  executor: SendExecutor,
  recipient: string,
  amountPicocredits: bigint
): Promise<SendPhase> {
  try {
    const txHash = await executor.send(recipient, amountPicocredits);
    return { state: "sent", txHash };
  } catch (error) {
    if (isFeeAboveApprovedError(error)) {
      return {
        state: "confirm_fee",
        recipient,
        amountPicocredits,
        requiredFee: error.requiredFee,
        approvedFee: error.approvedFee,
        reconfirmCount: 1,
      };
    }
    return {
      state: "error",
      message: error instanceof Error ? error.message : "Send failed",
    };
  }
}

/**
 * Execute a user-approved higher-fee retry via `sendWithMaxFee`, returning the
 * next {@link SendPhase}. Caps consecutive re-prompts at
 * {@link MAX_FEE_RECONFIRMS}.
 */
export async function runConfirmedFeeSend(
  executor: SendExecutor,
  pending: Extract<SendPhase, { state: "confirm_fee" }>
): Promise<SendPhase> {
  try {
    const txHash = await executor.sendWithMaxFee(
      pending.recipient,
      pending.amountPicocredits,
      pending.requiredFee
    );
    return { state: "sent", txHash };
  } catch (error) {
    if (isFeeAboveApprovedError(error)) {
      const nextCount = pending.reconfirmCount + 1;
      if (nextCount <= MAX_FEE_RECONFIRMS) {
        return {
          state: "confirm_fee",
          recipient: pending.recipient,
          amountPicocredits: pending.amountPicocredits,
          requiredFee: error.requiredFee,
          approvedFee: error.approvedFee,
          reconfirmCount: nextCount,
        };
      }
      return {
        state: "error",
        message: `Network fee kept rising after ${MAX_FEE_RECONFIRMS} confirmations (${formatPicocreditsToBth(error.requiredFee)} required). Nothing was sent.`,
      };
    }
    return {
      state: "error",
      message: error instanceof Error ? error.message : "Send failed",
    };
  }
}

export interface SendViewProps {
  balance: WalletBalance | null;
  recipient: string;
  amount: string;
  phase: SendPhase;
  onChangeRecipient: (value: string) => void;
  onChangeAmount: (value: string) => void;
  onSubmit: () => void | Promise<void>;
  onConfirmFee: () => void | Promise<void>;
  onDeclineFee: () => void;
  onDone: () => void;
}

/**
 * Pure, hook-free presentation view for the Send screen. Exported so Jest can
 * inspect rendered fee-consent elements and invoke button handlers directly
 * without an external React Native test renderer.
 */
export function SendView({
  balance,
  recipient,
  amount,
  phase,
  onChangeRecipient,
  onChangeAmount,
  onSubmit,
  onConfirmFee,
  onDeclineFee,
  onDone,
}: SendViewProps) {
  const parsedAmount = parseBthToPicocredits(amount);
  const recipientValid = recipient.trim().length > 0;
  const amountValid = parsedAmount != null;
  const insufficient =
    parsedAmount != null &&
    balance != null &&
    parsedAmount > balance.picocredits;
  const isSending = phase.state === "sending";
  const isConfirmingFee = phase.state === "confirm_fee";
  const canSubmit =
    recipientValid &&
    amountValid &&
    !insufficient &&
    !isSending &&
    !isConfirmingFee;

  if (phase.state === "sent") {
    return (
      <View style={styles.container}>
        <View style={styles.successContainer}>
          <Text style={styles.successIcon}>✅</Text>
          <Text style={styles.successTitle}>Transaction Sent</Text>
          <Text style={styles.successLabel}>Transaction hash</Text>
          <Text testID="sent-tx-hash" style={styles.txHash} selectable>
            {phase.txHash}
          </Text>
          <TouchableOpacity
            testID="sent-done-button"
            style={styles.button}
            onPress={onDone}
          >
            <Text style={styles.buttonText}>Done</Text>
          </TouchableOpacity>
        </View>
      </View>
    );
  }

  const totalWithRequiredFee =
    phase.state === "confirm_fee"
      ? phase.amountPicocredits + phase.requiredFee
      : null;
  const feeExceedsBalance =
    totalWithRequiredFee != null &&
    balance != null &&
    totalWithRequiredFee > balance.picocredits;

  return (
    <KeyboardAvoidingView
      style={styles.container}
      behavior={Platform.OS === "ios" ? "padding" : "height"}
    >
      <ScrollView contentContainerStyle={styles.content}>
        <View style={styles.balanceBox}>
          <Text style={styles.balanceLabel}>Available</Text>
          <Text style={styles.balanceText}>
            {balance?.formatted ?? "0.000000 BTH"}
          </Text>
        </View>

        <Text style={styles.inputLabel}>Recipient address</Text>
        <TextInput
          testID="recipient-input"
          style={styles.input}
          value={recipient}
          editable={!isSending}
          onChangeText={onChangeRecipient}
          placeholder="tbotho://2/…"
          placeholderTextColor="#666"
          autoCapitalize="none"
          autoCorrect={false}
        />

        <Text style={styles.inputLabel}>Amount (BTH)</Text>
        <TextInput
          testID="amount-input"
          style={styles.input}
          value={amount}
          editable={!isSending}
          onChangeText={onChangeAmount}
          placeholder="0.000000"
          placeholderTextColor="#666"
          keyboardType="decimal-pad"
        />

        {amount.length > 0 && !amountValid && (
          <Text style={styles.fieldHint}>Enter a valid positive amount</Text>
        )}
        {insufficient && (
          <Text style={styles.fieldError}>Insufficient balance</Text>
        )}

        {phase.state === "error" && (
          <View testID="send-error-box" style={styles.errorBox}>
            <Text style={styles.errorText}>{phase.message}</Text>
          </View>
        )}

        {phase.state === "confirm_fee" && (
          <View testID="fee-confirm-card" style={styles.feeConfirmBox}>
            <Text style={styles.feeConfirmTitle}>
              Higher Network Fee Required
            </Text>
            <Text style={styles.feeConfirmBody}>
              This transfer requires a higher network fee than initially
              approved. Nothing has been sent yet.
            </Text>

            <View style={styles.feeRow}>
              <Text style={styles.feeRowLabel}>Approved fee</Text>
              <Text testID="fee-approved-value" style={styles.feeRowValue}>
                {formatPicocreditsToBth(phase.approvedFee)}
              </Text>
            </View>

            <View style={styles.feeRow}>
              <Text style={styles.feeRowLabel}>Required fee</Text>
              <Text
                testID="fee-required-value"
                style={[styles.feeRowValue, styles.feeRowHighlight]}
              >
                {formatPicocreditsToBth(phase.requiredFee)}
              </Text>
            </View>

            <View style={[styles.feeRow, styles.feeTotalRow]}>
              <Text style={styles.feeRowLabel}>Total debit</Text>
              <Text testID="fee-total-value" style={styles.feeRowValue}>
                {formatPicocreditsToBth(
                  phase.amountPicocredits + phase.requiredFee
                )}
              </Text>
            </View>

            {feeExceedsBalance && (
              <Text style={styles.feeInsufficientText}>
                Amount plus required fee exceeds your available balance.
              </Text>
            )}

            <View style={styles.feeActions}>
              <TouchableOpacity
                testID="fee-confirm-cancel-button"
                style={styles.cancelButton}
                onPress={onDeclineFee}
              >
                <Text style={styles.cancelButtonText}>Cancel</Text>
              </TouchableOpacity>

              <TouchableOpacity
                testID="fee-confirm-approve-button"
                style={[
                  styles.approveButton,
                  feeExceedsBalance && styles.buttonDisabled,
                ]}
                onPress={onConfirmFee}
                disabled={feeExceedsBalance}
              >
                <Text style={styles.buttonText}>Approve Fee & Send</Text>
              </TouchableOpacity>
            </View>
          </View>
        )}

        {!isConfirmingFee && (
          <TouchableOpacity
            testID="send-submit-button"
            style={[styles.button, !canSubmit && styles.buttonDisabled]}
            onPress={onSubmit}
            disabled={!canSubmit}
          >
            {isSending ? (
              <ActivityIndicator color="#1a1a2e" />
            ) : (
              <Text style={styles.buttonText}>Send</Text>
            )}
          </TouchableOpacity>
        )}
      </ScrollView>
    </KeyboardAvoidingView>
  );
}

export default function SendScreen() {
  const router = useRouter();
  const { balance, send, sendWithMaxFee } = useWalletStore();

  const [recipient, setRecipient] = useState("");
  const [amount, setAmount] = useState("");
  const [phase, setPhase] = useState<SendPhase>({ state: "form" });

  const handleChangeRecipient = (value: string) => {
    setRecipient(value);
    if (phase.state === "error" || phase.state === "confirm_fee") {
      setPhase({ state: "form" });
    }
  };

  const handleChangeAmount = (value: string) => {
    setAmount(value);
    if (phase.state === "error" || phase.state === "confirm_fee") {
      setPhase({ state: "form" });
    }
  };

  const handleSend = async () => {
    const trimmedRecipient = recipient.trim();
    const parsedAmount = parseBthToPicocredits(amount);
    if (!trimmedRecipient) {
      setPhase({ state: "error", message: "Enter a recipient address" });
      return;
    }
    if (parsedAmount == null) {
      setPhase({ state: "error", message: "Enter a valid amount" });
      return;
    }
    if (balance != null && parsedAmount > balance.picocredits) {
      setPhase({ state: "error", message: "Insufficient balance" });
      return;
    }

    setPhase({ state: "sending" });
    const nextPhase = await runInitialSend(
      { send, sendWithMaxFee },
      trimmedRecipient,
      parsedAmount
    );
    setPhase(nextPhase);
  };

  const handleConfirmFee = async () => {
    if (phase.state !== "confirm_fee") return;
    const pending = phase;
    setPhase({ state: "sending" });
    const nextPhase = await runConfirmedFeeSend(
      { send, sendWithMaxFee },
      pending
    );
    setPhase(nextPhase);
  };

  const handleDeclineFee = () => {
    setPhase({ state: "form" });
  };

  return (
    <SendView
      balance={balance}
      recipient={recipient}
      amount={amount}
      phase={phase}
      onChangeRecipient={handleChangeRecipient}
      onChangeAmount={handleChangeAmount}
      onSubmit={handleSend}
      onConfirmFee={handleConfirmFee}
      onDeclineFee={handleDeclineFee}
      onDone={() => router.back()}
    />
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    backgroundColor: "#1a1a2e",
  },
  content: {
    padding: 24,
  },
  balanceBox: {
    backgroundColor: "#16213e",
    borderRadius: 12,
    padding: 16,
    marginBottom: 24,
    alignItems: "center",
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  balanceLabel: {
    color: "#888",
    fontSize: 12,
    marginBottom: 6,
  },
  balanceText: {
    color: "#fff",
    fontSize: 22,
    fontWeight: "700",
  },
  inputLabel: {
    color: "#fff",
    fontSize: 14,
    fontWeight: "500",
    marginBottom: 8,
  },
  input: {
    backgroundColor: "#16213e",
    borderRadius: 12,
    borderWidth: 1,
    borderColor: "#0f3460",
    padding: 16,
    color: "#fff",
    fontSize: 16,
    marginBottom: 16,
  },
  fieldHint: {
    color: "#888",
    fontSize: 12,
    marginTop: -8,
    marginBottom: 16,
  },
  fieldError: {
    color: "#ff6666",
    fontSize: 12,
    marginTop: -8,
    marginBottom: 16,
  },
  errorBox: {
    backgroundColor: "#3a0a0a",
    borderRadius: 8,
    padding: 14,
    marginBottom: 16,
    borderWidth: 1,
    borderColor: "#ff4444",
  },
  errorText: {
    color: "#ff6666",
    fontSize: 14,
  },
  feeConfirmBox: {
    backgroundColor: "#16213e",
    borderRadius: 12,
    padding: 16,
    marginBottom: 16,
    borderWidth: 1,
    borderColor: "#f5a623",
  },
  feeConfirmTitle: {
    color: "#f5a623",
    fontSize: 16,
    fontWeight: "700",
    marginBottom: 8,
  },
  feeConfirmBody: {
    color: "#ccc",
    fontSize: 13,
    lineHeight: 18,
    marginBottom: 14,
  },
  feeRow: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    paddingVertical: 6,
  },
  feeTotalRow: {
    borderTopWidth: 1,
    borderTopColor: "#0f3460",
    marginTop: 6,
    paddingTop: 10,
  },
  feeRowLabel: {
    color: "#999",
    fontSize: 13,
  },
  feeRowValue: {
    color: "#fff",
    fontSize: 13,
    fontFamily: "Courier",
    fontWeight: "600",
  },
  feeRowHighlight: {
    color: "#f5a623",
  },
  feeInsufficientText: {
    color: "#ff6666",
    fontSize: 12,
    marginTop: 10,
  },
  feeActions: {
    flexDirection: "row",
    gap: 12,
    marginTop: 16,
  },
  cancelButton: {
    flex: 1,
    backgroundColor: "transparent",
    borderRadius: 12,
    borderWidth: 1,
    borderColor: "#666",
    padding: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  cancelButtonText: {
    color: "#fff",
    fontSize: 15,
    fontWeight: "600",
  },
  approveButton: {
    flex: 2,
    backgroundColor: "#00d9ff",
    borderRadius: 12,
    padding: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  button: {
    backgroundColor: "#00d9ff",
    borderRadius: 12,
    padding: 16,
    alignItems: "center",
    marginTop: 8,
  },
  buttonDisabled: {
    opacity: 0.5,
  },
  buttonText: {
    color: "#1a1a2e",
    fontSize: 16,
    fontWeight: "700",
  },

  // Success view
  successContainer: {
    flex: 1,
    padding: 24,
    justifyContent: "center",
    alignItems: "center",
  },
  successIcon: {
    fontSize: 64,
    marginBottom: 16,
  },
  successTitle: {
    color: "#fff",
    fontSize: 24,
    fontWeight: "700",
    marginBottom: 24,
  },
  successLabel: {
    color: "#888",
    fontSize: 12,
    marginBottom: 8,
  },
  txHash: {
    color: "#00d9ff",
    fontSize: 13,
    fontFamily: "Courier",
    textAlign: "center",
    marginBottom: 32,
    paddingHorizontal: 16,
  },
});
