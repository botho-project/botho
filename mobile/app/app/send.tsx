import { PaymentRecovery } from "../src/components/PaymentRecovery";
import { useRef, useState } from "react";
import { IS_TESTNET } from "../src/config/network";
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
import type { CtCheckoutReview, CtPaymentStatus } from "../src/types/wallet";
import { FeeAboveApprovedError, NativeWallet } from "../src/native/walletModule";
import { useWalletStore } from "../src/store/walletStore";

/** 1 BTH = 1e12 picocredits. */
const PICOCREDITS_PER_BTH = 1_000_000_000_000n;

/**
 * Parse a decimal BTH string into picocredits (bigint). Returns null if the
 * input is not a valid positive amount with at most 12 decimal places.
 */
function parseBthToPicocredits(input: string): bigint | null {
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

const INITIAL_FEE = 100_000_000n;

function formatBth(value: bigint): string {
  const whole = value / PICOCREDITS_PER_BTH;
  const fraction = (value % PICOCREDITS_PER_BTH).toString().padStart(12, "0").replace(/0+$/, "");
  return (fraction ? whole + "." + fraction : whole.toString()) + " BTH";
}

type Payment = { recipient: string; amount: bigint };

type SendPhase =
  | { state: "form" }
  | { state: "sending" }
  | { state: "feeApproval"; payment: Payment; requiredFee: bigint; approvedFee: bigint }
  | { state: "checkoutReview"; review: CtCheckoutReview }
  | { state: "sent"; txHash: string; receiptStatus?: CtPaymentStatus }
  | { state: "error"; message: string };

export default function SendScreen() {
  return <PaymentRecovery><SendForm /></PaymentRecovery>;
}

function SendForm() {
  const router = useRouter();
  const { balance, send } = useWalletStore();

  const sending = useRef(false);
  const [showFullAddress, setShowFullAddress] = useState(false);
  const [recipient, setRecipient] = useState("");
  const [amount, setAmount] = useState("");
  const [phase, setPhase] = useState<SendPhase>({ state: "form" });

  const parsedAmount = parseBthToPicocredits(amount);
  const recipientValid = recipient.trim().length > 0;
  const amountValid = parsedAmount != null;
  const confidential = NativeWallet.confidentialCheckout;
  const insufficient =
    !confidential && parsedAmount != null &&
    balance != null &&
    parsedAmount > balance.picocredits;
  const canSubmit =
    recipientValid &&
    amountValid &&
    !insufficient &&
    phase.state !== "sending";

  const submit = async (payment: Payment, maximumFee: bigint) => {
    if (sending.current) return;
    sending.current = true;
    setShowFullAddress(false);
    setPhase({ state: "sending" });
    try {
      const txHash = await send(payment.recipient, payment.amount, maximumFee);
      setPhase({ state: "sent", txHash });
    } catch (error) {
      if (error instanceof FeeAboveApprovedError) {
        setPhase({ state: "feeApproval", payment, requiredFee: error.requiredFee, approvedFee: error.approvedFee });
      } else {
        setPhase({ state: "error", message: error instanceof Error ? error.message : "Send failed" });
      }
    } finally {
      sending.current = false;
    }
  };

  const checkout = async (payment: Payment | CtCheckoutReview) => {
    if (sending.current) return;
    sending.current = true;
    setPhase({ state: "sending" });
    try {
      if ("approvalId" in payment) {
        const receipt = await NativeWallet.submitConfidentialCheckout(payment.approvalId);
        setPhase({ state: "sent", txHash: receipt.txHash, receiptStatus: receipt.status });
      } else {
        setShowFullAddress(false);
        const review = await NativeWallet.reviewConfidentialCheckout(payment.recipient, payment.amount);
        setPhase({ state: "checkoutReview", review });
      }
    } catch (cause) {
      setPhase({ state: "error", message: cause instanceof Error ? cause.message : "Payment could not be completed." });
    } finally {
      sending.current = false;
    }
  };

  if (phase.state === "checkoutReview") {
    const { review } = phase;
    return <ScrollView style={styles.container} contentContainerStyle={styles.content}>
      <Text accessibilityRole="header" style={styles.successTitle}>Review confidential payment</Text>
      <Text style={styles.inputLabel}>Recipient</Text>
      <Text selectable style={styles.txHash}>{showFullAddress || review.recipient.length <= 64
        ? review.recipient : review.recipient.slice(0, 28) + "…" + review.recipient.slice(-20)}</Text>
      {review.recipient.length > 64 && <TouchableOpacity accessibilityRole="button"
        accessibilityState={{ expanded: showFullAddress }} onPress={() => setShowFullAddress(!showFullAddress)}>
        <Text style={styles.addressToggle}>{showFullAddress ? "Collapse address" : "View full address"}</Text>
      </TouchableOpacity>}
      <Text style={styles.inputLabel}>Payment amount: {formatBth(review.amount)}</Text>
      <Text style={styles.inputLabel}>Network fee: {formatBth(review.fee)}</Text>
      {review.feeWindow && <Text style={styles.inputLabel}>
        {review.feeWindow.nextFee === null
          ? `Fee projected through block ${review.feeWindow.through}.`
          : `Fee projected to change to ${formatBth(review.feeWindow.nextFee)} at block ${review.feeWindow.through + 1n}.`}
      </Text>}
      <Text style={styles.inputLabel}>Total: {formatBth(review.amount + review.fee)}</Text>
      <Text style={styles.inputLabel}>Change to your wallet: {formatBth(review.change)}</Text>
      <TouchableOpacity accessibilityRole="button" style={styles.button} onPress={() => checkout(review)}>
        <Text style={styles.buttonText}>Approve and send</Text>
      </TouchableOpacity>
      <TouchableOpacity accessibilityRole="button" style={styles.cancelButton} onPress={async () => {
        if (sending.current) return;
        sending.current = true;
        try {
          await NativeWallet.cancelConfidentialCheckout(review.approvalId);
          setPhase({ state: "form" });
        } catch (cause) {
          setPhase({ state: "error", message: cause instanceof Error ? cause.message : "Could not cancel payment." });
        } finally { sending.current = false; }
      }}>
        <Text style={styles.inputLabel}>Cancel</Text>
      </TouchableOpacity>
    </ScrollView>;
  }

  if (phase.state === "feeApproval") {
    return (
      <ScrollView style={styles.container} contentContainerStyle={styles.content}>
        <Text accessibilityRole="header" style={styles.successTitle}>Approve higher network fee?</Text>
        <Text style={styles.inputLabel}>Payment amount: {formatBth(phase.payment.amount)}</Text>
        <Text style={styles.inputLabel}>Previously approved fee: {formatBth(phase.approvedFee)}</Text>
        <Text style={styles.inputLabel}>Required fee: {formatBth(phase.requiredFee)}</Text>
        <Text style={styles.inputLabel}>Recipient</Text>
        <Text selectable style={styles.reviewAddress}>
          {showFullAddress || phase.payment.recipient.length <= 64
            ? phase.payment.recipient
            : phase.payment.recipient.slice(0, 28) + "…" + phase.payment.recipient.slice(-24)}
        </Text>
        {phase.payment.recipient.length > 64 && (
          <TouchableOpacity accessibilityRole="button" accessibilityState={{ expanded: showFullAddress }}
            onPress={() => setShowFullAddress(!showFullAddress)}>
            <Text style={styles.addressToggle}>{showFullAddress ? "Collapse address" : "View full address"}</Text>
          </TouchableOpacity>
        )}
        <TouchableOpacity accessibilityRole="button" style={styles.button}
          onPress={() => submit(phase.payment, phase.requiredFee)}>
          <Text style={styles.buttonText}>Approve fee and send</Text>
        </TouchableOpacity>
        <TouchableOpacity accessibilityRole="button" style={styles.cancelButton} onPress={() => setPhase({ state: "form" })}>
          <Text style={styles.inputLabel}>Cancel</Text>
        </TouchableOpacity>
      </ScrollView>
    );
  }

  if (phase.state === "sent") {
    return (
      <View style={styles.container}>
        <View style={styles.successContainer}>
          {(!phase.receiptStatus || phase.receiptStatus === "confirmed") && <Text style={styles.successIcon}>✅</Text>}
          <Text style={styles.successTitle}>{phase.receiptStatus === "confirmed" ? "Payment confirmed" : phase.receiptStatus === "pending" ? "Payment pending" : "Transaction Sent"}</Text>
          <Text style={styles.successLabel}>Transaction hash</Text>
          <Text style={styles.txHash} selectable>
            {phase.txHash}
          </Text>
          <TouchableOpacity
            style={styles.button}
            onPress={() => router.back()}
          >
            <Text style={styles.buttonText}>Done</Text>
          </TouchableOpacity>
        </View>
      </View>
    );
  }

  return (
    <KeyboardAvoidingView
      style={styles.container}
      behavior={Platform.OS === "ios" ? "padding" : "height"}
    >
      <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={styles.content}>
        {!confidential && <View style={styles.balanceBox}>
          <Text style={styles.balanceLabel}>Available</Text>
          <Text style={styles.balanceText}>
            {balance?.formatted ?? "0.000000 BTH"}
          </Text>
        </View>}

        <Text style={styles.inputLabel}>Recipient address</Text>
        <TextInput
          style={styles.input}
          editable={phase.state !== "sending"}
          accessibilityLabel="Recipient address"
          value={recipient}
          onChangeText={(v) => {
            setRecipient(v);
            if (phase.state === "error") setPhase({ state: "form" });
          }}
          placeholder={IS_TESTNET ? "tbotho://2/…" : "botho://2/…"}
          placeholderTextColor="#666"
          autoCapitalize="none"
          autoCorrect={false}
        />

        <Text style={styles.inputLabel}>Amount (BTH)</Text>
        <TextInput
          style={styles.input}
          editable={phase.state !== "sending"}
          accessibilityLabel="Amount in BTH"
          value={amount}
          onChangeText={(v) => {
            setAmount(v);
            if (phase.state === "error") setPhase({ state: "form" });
          }}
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
          <View style={styles.errorBox}>
            <Text style={styles.errorText}>{phase.message}</Text>
          </View>
        )}

        {!confidential && <Text style={styles.inputLabel}>Maximum network fee: {formatBth(INITIAL_FEE)}</Text>}
        <TouchableOpacity
          accessibilityRole="button"
          style={[styles.button, !canSubmit && styles.buttonDisabled]}
          onPress={() => {
            if (canSubmit && parsedAmount !== null) {
              const payment = { recipient: recipient.trim(), amount: parsedAmount };
              if (confidential) void checkout(payment);
              else void submit(payment, INITIAL_FEE);
            }
          }}
          disabled={!canSubmit}
        >
          {phase.state === "sending" ? (
            <ActivityIndicator color="#1a1a2e" />
          ) : (
            <Text style={styles.buttonText}>{confidential ? "Review payment" : "Send"}</Text>
          )}
        </TouchableOpacity>
      </ScrollView>
    </KeyboardAvoidingView>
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
  reviewAddress: { color: "#fff", fontSize: 14, marginBottom: 8 },
  addressToggle: { color: "#00d9ff", paddingVertical: 8, marginBottom: 8 },
  cancelButton: { alignItems: "center", padding: 16 },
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
    fontSize: 18,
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
