import { useWalletStore } from "./walletStore";
import { NativeWallet } from "../native/walletModule";

jest.mock("../native/keychain", () => ({ saveNodeUrl: jest.fn() }));
jest.mock("../native/walletModule", () => ({ NativeWallet: {
  getBalance: jest.fn(), getTransactionHistory: jest.fn(), setNodeUrl: jest.fn(), getNodeStatus: jest.fn(),
} }));

it("keeps the selected node's balance, history and status when the old node replies late", async () => {
  const store = useWalletStore;
  store.setState({ nodeUrl: "old", isUnlocked: true });
  const fresh = { picocredits: 10n, formatted: "ten", utxoCount: 1, syncHeight: 8 };
  const previous = { ...fresh, picocredits: 0n, syncHeight: 20 };
  const oldStatus = { network: "botho-testnet", chainHeight: 20, version: "0.6", syncStatus: "synced", peerCount: 0 };
  const status = { ...oldStatus, chainHeight: 8 };
  let doneBalance!: (value: typeof fresh) => void;
  let doneStatus!: (value: typeof status) => void;
  let failHistory!: (reason: Error) => void;
  jest.mocked(NativeWallet.getBalance).mockImplementationOnce(() => new Promise(resolve => { doneBalance = resolve; })).mockResolvedValue(fresh);
  jest.mocked(NativeWallet.getTransactionHistory).mockImplementationOnce(() => new Promise((_, reject) => { failHistory = reject; })).mockResolvedValue([]);
  jest.mocked(NativeWallet.getNodeStatus).mockImplementationOnce(() => new Promise(resolve => { doneStatus = resolve; })).mockResolvedValue(status);

  const oldReads = Promise.all([store.getState().refreshBalance(), store.getState().refreshTransactions(), store.getState().refreshNodeStatus()]);
  await store.getState().setNodeUrl("selected");
  expect(store.getState()).toMatchObject({ nodeUrl: "selected", balance: fresh, nodeStatus: status });
  doneBalance(previous);
  doneStatus(oldStatus);
  failHistory(new Error("old node offline"));
  await oldReads;
  expect(store.getState()).toMatchObject({ balance: fresh, transactions: [], nodeStatus: status, error: null });
});
