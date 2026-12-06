/* global afterEach, beforeEach, expect, it, jest */
import React, { act } from "react";
import { create } from "react-test-renderer";
import { Text, TextInput, TouchableOpacity } from "react-native";
import SendScreen from "../../app/send";
import { useWalletStore } from "../store/walletStore";

const mockRead = jest.fn();
const mockCheck = jest.fn();
const mockSend = jest.fn();
jest.mock("expo-router", () => ({
  useRouter: () => ({ back: jest.fn() }),
  useFocusEffect: effect => require("react").useEffect(effect, [effect]),
}));
jest.mock("../native/keychain", () => ({}));
jest.mock("expo", () => ({
  requireOptionalNativeModule: () => ({
    latestCt1Payment: () => mockRead(),
    refreshCt1Payment: (...args) => mockCheck(...args),
    sendWithFeeApproval: (...args) => mockSend(...args),
  }),
}));
const txHash = "19".repeat(32);
const receipt = status => JSON.stringify({ status, receipt: { txHash, parentHeight: "18113" } });
const node = "https://wallet.example";
let screen;
async function open() {
  await act(async () => { screen = create(<SendScreen />); });
}
function phrases() {
  return screen.root.findAllByType(Text).flatMap(node => React.Children.toArray(node.props.children));
}
async function retry() {
  const check = screen.root.findAllByType(TouchableOpacity).find(
    button => button.findAllByType(Text).some(text => text.props.children === "Check again")
  );
  await act(async () => check.props.onPress());
}
beforeEach(() => {
  jest.resetAllMocks();
  useWalletStore.setState({ isUnlocked: true, address: { display: "customer" }, nodeUrl: node });
});
afterEach(async () => {
  if (screen) await act(async () => screen.unmount());
  expect(mockSend).not.toHaveBeenCalled();
});

it.each(["confirmed", "excluded"])("allows the form after certified %s", async terminal => {
  mockRead.mockResolvedValue(receipt("pending"));
  mockCheck.mockRejectedValueOnce(new Error("Receipt service unavailable")).mockResolvedValueOnce(terminal);
  await open();
  expect(phrases()).toEqual(expect.arrayContaining(["Previous payment pending", txHash, "Receipt service unavailable"]));
  expect(phrases()).not.toContain("Recipient address");
  await retry();
  expect(phrases()).toEqual(expect.arrayContaining(["Previous payment " + terminal, "Recipient address"]));
  expect(mockCheck.mock.calls).toEqual([[txHash, node], [txHash, node]]);
});

it("checks an independent receipt archive with no selected payment node", async () => {
  useWalletStore.setState({ nodeUrl: "" });
  mockRead.mockResolvedValue(receipt("pending"));
  mockCheck.mockResolvedValue("confirmed");
  await open();
  expect(mockCheck).not.toHaveBeenCalled();
  expect(phrases()).not.toContain("Recipient address");
  await act(async () => screen.root.findByType(TextInput).props.onChangeText("http://127.0.0.1:39175"));
  await retry();
  expect(mockCheck.mock.calls).toEqual([[txHash, "http://127.0.0.1:39175"]]);
  expect(useWalletStore.getState().nodeUrl).toBe("");
  expect(phrases()).toContain("Recipient address");
});

it("keeps Send closed on an unreadable receipt or an unrecognized remote result", async () => {
  mockRead.mockResolvedValueOnce("{}").mockResolvedValue(receipt("pending"));
  mockCheck.mockResolvedValue("received");
  await open();
  expect(phrases()).toContain("Saved payment unavailable");
  expect(phrases()).not.toContain("Recipient address");
  await retry();
  expect(phrases()).toContain("Invalid saved payment status.");
  expect(phrases()).not.toContain("Recipient address");
});

it("discards a delayed settlement when a different account unlocks", async () => {
  let resolveOld;
  mockRead.mockResolvedValueOnce(receipt("pending")).mockResolvedValueOnce(null);
  mockCheck.mockImplementation(() => new Promise(resolve => { resolveOld = resolve; }));
  await open();
  expect(phrases()).not.toContain("Recipient address");
  await act(async () => useWalletStore.setState({ address: { display: "new customer" } }));
  await act(async () => resolveOld("confirmed"));
  expect(phrases()).toContain("Recipient address");
  expect(phrases()).not.toContain(txHash);
});
