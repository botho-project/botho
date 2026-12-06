import { PaymentRecovery } from "../src/components/PaymentRecovery";
/**
 * Home Screen
 *
 * Main wallet view showing balance and quick actions.
 * Redirects to setup/unlock if wallet is not available.
 */

import { IS_TESTNET } from "../src/config/network";
import { useEffect } from "react";
import {
  View,
  Text,
  StyleSheet,
  TouchableOpacity,
  ActivityIndicator,
  RefreshControl,
  ScrollView,
} from "react-native";
import { useRouter } from "expo-router";
import { useWalletStore } from "../src/store/walletStore";
import { hasStoredWallet } from "../src/native/keychain";

export default function HomeScreen() {
  const router = useRouter();
  const {
    isUnlocked,
    isLoading,
    error,
    address,
    balance,
    transactions,
    nodeStatus,
    nodeUrl,
    refreshBalance,
    refreshTransactions,
    refreshNodeStatus,
    clearError,
  } = useWalletStore();

  // A newly created or manually restored wallet can be unlocked in memory.
  // Check secure storage only when choosing where to send a locked session.
  useEffect(() => {
    if (isUnlocked) return;

    let active = true;
    const routeLockedWallet = async () => {
      const stored = await hasStoredWallet();
      if (!active || useWalletStore.getState().isUnlocked) return;
      if (stored) {
        router.push("/unlock");
      } else {
        router.replace("/setup");
      }
    };

    void routeLockedWallet();
    return () => { active = false; };
  }, [isUnlocked, router]);

  // Refresh balance + history + node health whenever the wallet is unlocked.
  useEffect(() => {
    if (isUnlocked && nodeUrl) {
      refreshBalance();
      refreshTransactions();
      refreshNodeStatus();
    }
  }, [isUnlocked, nodeUrl, refreshBalance, refreshTransactions, refreshNodeStatus]);

  const handleRefresh = () => {
    clearError();
    refreshBalance();
    refreshTransactions();
    refreshNodeStatus();
  };

  /** Format a picocredit bigint amount as a signed BTH string. */
  const formatAmount = (amount: bigint): string => {
    const isNegative = amount < 0n;
    const abs = isNegative ? -amount : amount;
    const bth = Number(abs) / 1_000_000_000_000;
    return `${isNegative ? "-" : "+"}${bth.toFixed(6)} BTH`;
  };

  const recentTransactions = transactions.slice(0, 3);

  if (!isUnlocked) {
    return (
      <View style={styles.container}>
        <ActivityIndicator size="large" color="#00d9ff" />
        <Text style={styles.loadingText}>Loading wallet...</Text>
      </View>
    );
  }

  return (
    <ScrollView
      style={styles.container}
      contentContainerStyle={styles.content}
      refreshControl={
        <RefreshControl
          refreshing={isLoading}
          onRefresh={handleRefresh}
          tintColor="#00d9ff"
        />
      }
    >
      {/* Balance Card */}
      <View style={styles.balanceCard}>
        <Text style={styles.balanceLabel}>Total Balance</Text>
        <Text style={styles.balanceAmount}>
          {balance?.formatted ?? "0.000000 BTH"}
        </Text>
        <Text style={styles.addressText} numberOfLines={1}>
          {address?.display ?? "Loading..."}
        </Text>
      </View>

      {/* Node selector */}
      <TouchableOpacity
        style={styles.nodeRow}
        onPress={() => router.push("/node-picker")}
      >
        <View
          style={[
            styles.nodeDot,
            nodeStatus ? styles.nodeDotOk : styles.nodeDotDown,
          ]}
        />
        <Text style={styles.nodeRowText} numberOfLines={1}>
          {nodeUrl || "Select a node"}
          {nodeStatus ? ` • height ${nodeStatus.chainHeight}` : " • offline"}
        </Text>
        <Text style={styles.nodeRowChevron}>Change ›</Text>
      </TouchableOpacity>

      {/* Error Banner */}
      {error && (
        <View style={styles.errorBanner}>
          <Text style={styles.errorText}>{error}</Text>
          <TouchableOpacity onPress={clearError}>
            <Text style={styles.errorDismiss}>Dismiss</Text>
          </TouchableOpacity>
        </View>
      )}

      <PaymentRecovery />

      {/* Quick Actions */}
      <View style={styles.actionsRow}>
        <TouchableOpacity
          style={styles.actionButton}
          onPress={() => router.push("/receive")}
        >
          <Text style={styles.actionIcon}>↓</Text>
          <Text style={styles.actionLabel}>Receive</Text>
        </TouchableOpacity>

        <TouchableOpacity
          style={styles.actionButton}
          onPress={() => router.push("/send")}
        >
          <Text style={styles.actionIcon}>↑</Text>
          <Text style={styles.actionLabel}>Send</Text>
        </TouchableOpacity>
      </View>

      {IS_TESTNET && (
        <TouchableOpacity
          style={styles.faucetButton}
          onPress={() => router.push("/faucet")}
        >
          <Text style={styles.faucetIcon}>🚰</Text>
          <Text style={styles.faucetLabel}>Get Testnet Coins</Text>
        </TouchableOpacity>
      )}

      {/* Recent Transactions */}
      <View style={styles.section}>
        <View style={styles.sectionHeader}>
          <Text style={styles.sectionTitle}>Recent Transactions</Text>
          <TouchableOpacity onPress={() => router.push("/transactions")}>
            <Text style={styles.seeAllLink}>See All</Text>
          </TouchableOpacity>
        </View>

        {recentTransactions.length === 0 ? (
          <View style={styles.emptyState}>
            <Text style={styles.emptyText}>No transactions yet</Text>
            <Text style={styles.emptySubtext}>
              {IS_TESTNET ? "Use the faucet to get testnet coins, then send and receive" : "Share your address to receive BTH."}
            </Text>
          </View>
        ) : (
          recentTransactions.map((tx) => {
            const isReceive = tx.direction === "receive";
            return (
              <View key={tx.txHash} style={styles.txItem}>
                <Text
                  style={[
                    styles.txArrow,
                    isReceive ? styles.txArrowReceive : styles.txArrowSend,
                  ]}
                >
                  {isReceive ? "↓" : "↑"}
                </Text>
                <View style={styles.txInfo}>
                  <Text style={styles.txType}>
                    {isReceive ? "Received" : "Sent"}
                  </Text>
                  <Text style={styles.txMeta}>Block {tx.blockHeight}</Text>
                </View>
                <Text
                  style={[
                    styles.txAmount,
                    isReceive
                      ? styles.txAmountReceive
                      : styles.txAmountSend,
                  ]}
                >
                  {formatAmount(tx.amount)}
                </Text>
              </View>
            );
          })
        )}
      </View>

      {/* Sync Status */}
      <View style={styles.syncStatus}>
        <View style={styles.syncDot} />
        <Text style={styles.syncText}>
          Wallet synced to block {balance?.syncHeight ?? 0}
          {nodeStatus ? ` • node at ${nodeStatus.chainHeight}` : ""}
        </Text>
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    backgroundColor: "#1a1a2e",
  },
  content: {
    padding: 20,
  },
  loadingText: {
    color: "#888",
    marginTop: 16,
    fontSize: 16,
  },

  // Balance Card
  balanceCard: {
    backgroundColor: "#16213e",
    borderRadius: 16,
    padding: 24,
    alignItems: "center",
    marginBottom: 24,
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  balanceLabel: {
    color: "#888",
    fontSize: 14,
    marginBottom: 8,
  },
  balanceAmount: {
    color: "#fff",
    fontSize: 36,
    fontWeight: "700",
    marginBottom: 12,
  },
  addressText: {
    color: "#00d9ff",
    fontSize: 12,
    fontFamily: "Courier",
  },

  // Node row
  nodeRow: {
    flexDirection: "row",
    alignItems: "center",
    backgroundColor: "#16213e",
    borderRadius: 10,
    padding: 12,
    marginBottom: 16,
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  nodeDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
    marginRight: 10,
  },
  nodeDotOk: {
    backgroundColor: "#00ff88",
  },
  nodeDotDown: {
    backgroundColor: "#ff4444",
  },
  nodeRowText: {
    color: "#aaa",
    fontSize: 12,
    flex: 1,
  },
  nodeRowChevron: {
    color: "#00d9ff",
    fontSize: 12,
    marginLeft: 8,
  },

  // Faucet button
  faucetButton: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: "#16213e",
    borderRadius: 12,
    padding: 16,
    marginBottom: 32,
    borderWidth: 1,
    borderColor: "#00ff88",
  },
  faucetIcon: {
    fontSize: 20,
    marginRight: 10,
  },
  faucetLabel: {
    color: "#00ff88",
    fontSize: 16,
    fontWeight: "600",
  },

  // Recent transaction rows
  txItem: {
    flexDirection: "row",
    alignItems: "center",
    backgroundColor: "#16213e",
    borderRadius: 10,
    padding: 14,
    marginBottom: 8,
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  txArrow: {
    fontSize: 18,
    marginRight: 12,
  },
  txArrowReceive: {
    color: "#00ff88",
  },
  txArrowSend: {
    color: "#ff4444",
  },
  txInfo: {
    flex: 1,
  },
  txType: {
    color: "#fff",
    fontSize: 15,
    fontWeight: "500",
  },
  txMeta: {
    color: "#888",
    fontSize: 12,
    marginTop: 2,
  },
  txAmount: {
    fontSize: 14,
    fontWeight: "600",
    fontFamily: "Courier",
  },
  txAmountReceive: {
    color: "#00ff88",
  },
  txAmountSend: {
    color: "#ff4444",
  },

  // Error Banner
  errorBanner: {
    backgroundColor: "#ff4444",
    borderRadius: 8,
    padding: 12,
    marginBottom: 16,
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
  },
  errorText: {
    color: "#fff",
    flex: 1,
  },
  errorDismiss: {
    color: "#fff",
    fontWeight: "600",
    marginLeft: 12,
  },

  // Actions
  actionsRow: {
    flexDirection: "row",
    justifyContent: "space-around",
    marginBottom: 32,
  },
  actionButton: {
    backgroundColor: "#16213e",
    borderRadius: 12,
    padding: 20,
    alignItems: "center",
    width: "45%",
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  actionIcon: {
    fontSize: 24,
    color: "#00d9ff",
    marginBottom: 8,
  },
  actionLabel: {
    color: "#fff",
    fontSize: 16,
    fontWeight: "500",
  },

  // Section
  section: {
    marginBottom: 24,
  },
  sectionHeader: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    marginBottom: 12,
  },
  sectionTitle: {
    color: "#fff",
    fontSize: 18,
    fontWeight: "600",
  },
  seeAllLink: {
    color: "#00d9ff",
    fontSize: 14,
  },

  // Empty State
  emptyState: {
    backgroundColor: "#16213e",
    borderRadius: 12,
    padding: 32,
    alignItems: "center",
    borderWidth: 1,
    borderColor: "#0f3460",
  },
  emptyText: {
    color: "#888",
    fontSize: 16,
    marginBottom: 8,
  },
  emptySubtext: {
    color: "#666",
    fontSize: 14,
    textAlign: "center",
  },

  // Sync Status
  syncStatus: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    paddingVertical: 16,
  },
  syncDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
    backgroundColor: "#00ff88",
    marginRight: 8,
  },
  syncText: {
    color: "#888",
    fontSize: 12,
  },
});
