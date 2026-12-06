import { useCallback, useState, type ReactNode } from "react";
import { useFocusEffect } from "expo-router";
import { StyleSheet, Text, TextInput, TouchableOpacity, View } from "react-native";
import { NativeWallet } from "../native/walletModule";
import { useWalletStore } from "../store/walletStore";
import type { CtPaymentReceipt } from "../types/wallet";

type Snapshot = {
  receipt: CtPaymentReceipt | null;
  error?: string;
};

const titles = {
  pending: "Previous payment pending",
  confirmed: "Previous payment confirmed",
  excluded: "Previous payment excluded",
};

export function PaymentRecovery({ children }: { children?: ReactNode }) {
  const account = useWalletStore(s => s.isUnlocked ? s.address?.display : undefined);
  const node = useWalletStore(s => s.nodeUrl);
  if (!account) return null;
  return <AccountRecovery key={JSON.stringify([account, node])} node={NativeWallet.confidentialReceiptEndpoint ?? node}>
    {children}
  </AccountRecovery>;
}

function AccountRecovery({ node, children }: {
  node: string; children?: ReactNode;
}) {
  const [draftUrl, setDraftUrl] = useState(node);
  const [request, setRequest] = useState({ url: node });
  const [snapshot, setSnapshot] = useState<Snapshot>();

  useFocusEffect(useCallback(() => {
    let active = true;
    setSnapshot(undefined);
    const check = async () => {
      let receipt: CtPaymentReceipt | null = null;
      try {
        receipt = await NativeWallet.latestCt1Payment();
        if (!active) return;
        if (receipt?.status === "pending") {
          setSnapshot({ receipt });
          if (request.url) {
            const status = await NativeWallet.refreshCt1Payment(receipt.txHash, request.url);
            receipt = { ...receipt, status };
          }
        }
        if (active) setSnapshot({ receipt });
      } catch (cause) {
        if (active) setSnapshot({
          receipt,
          error: cause instanceof Error ? cause.message : "Could not check the saved payment.",
        });
      }
    };
    void check();
    return () => { active = false; };
  }, [request]));

  if (!snapshot) {
    return children ? <Text style={styles.message}>Checking saved payment…</Text> : null;
  }
  const { receipt, error } = snapshot;
  if (!receipt && !error) return <>{children}</>;
  const pending = receipt?.status === "pending";
  return <>
    <View style={styles.card}>
      <Text accessibilityRole="header" style={styles.title}>
        {receipt ? titles[receipt.status] : "Saved payment unavailable"}
      </Text>
      {receipt && <Text selectable style={styles.hash}>{receipt.txHash}</Text>}
      {pending && <Text style={styles.message}>Waiting for the certified block after height {receipt.parentHeight}.</Text>}
      {receipt?.status === "excluded" && <Text style={styles.message}>This payment was never included in its authorized block.</Text>}
      {error && <Text accessibilityRole="alert" style={styles.message}>{error}</Text>}
      {pending && <>
        <Text style={styles.message}>Receipt service URL</Text>
        <TextInput accessibilityLabel="Receipt service URL" value={draftUrl} onChangeText={setDraftUrl}
          placeholder="https://…" placeholderTextColor="#a8b7c7" keyboardType="url"
          autoCapitalize="none" autoCorrect={false} style={styles.input} />
      </>}
      {(pending || error) && <TouchableOpacity accessibilityRole="button" disabled={pending && !draftUrl.trim()}
        onPress={() => setRequest({ url: draftUrl.trim() })} style={styles.button}>
        <Text style={styles.action}>Check again</Text>
      </TouchableOpacity>}
    </View>
    {!error && !pending && children}
  </>;
}

const styles = StyleSheet.create({
  card: { backgroundColor: "#19263a", borderRadius: 12, padding: 16, marginVertical: 8, gap: 8 },
  title: { color: "#ffffff", fontSize: 17, fontWeight: "600" },
  hash: { color: "#c9d7e6", fontSize: 13 },
  message: { color: "#c9d7e6", fontSize: 15, paddingVertical: 4 },
  input: { borderWidth: 1, borderColor: "#8292a3", color: "#ffffff", padding: 10, borderRadius: 6 },
  button: { alignSelf: "flex-start", paddingVertical: 10 },
  action: { color: "#40dfff", fontSize: 16 },
});
