/* global afterEach, beforeEach, expect, it, jest */
import React, { act } from "react";
import { create } from "react-test-renderer";
import { Text, TextInput, TouchableOpacity } from "react-native";
import SendScreen from "../../app/send";
import { useWalletStore } from "../store/walletStore";

const mockSend = jest.fn();
jest.mock("expo-router", () => ({ useRouter: () => ({ back: jest.fn() }), useFocusEffect: fn => require("react").useEffect(fn, [fn]) }));
jest.mock("../native/keychain", () => ({}));
jest.mock("expo", () => ({
  requireOptionalNativeModule: () => ({
    latestCt1Payment: async () => null,
    sendWithFeeApproval: (...args) => mockSend(...args),
    getBalance: async () => ({ picocredits: "10000000000000000", formatted: "10000 BTH", utxoCount: 1, syncHeight: "20" }),
    getTransactionHistory: async () => [],
  }),
}));

const recipient = "tbotho://2/recipient";
const amount = "9007199254740993";
const initialFee = "100000000";
const raisedFee = "100000001";
let screen;

function higher(approvedFee, requiredFee) {
  return { status: "feeAboveApproved", approvedFee, requiredFee };
}

function visibleText() {
  return screen.root.findAllByType(Text).map(node => React.Children.toArray(node.props.children).join("")).join("\n");
}

function button(label) {
  return screen.root.findAllByType(TouchableOpacity).find(node =>
    node.findAllByType(Text).some(text => text.props.children === label)
  );
}

async function press(label) {
  await act(async () => { await button(label).props.onPress(); });
}

beforeEach(async () => {
  mockSend.mockReset();
  useWalletStore.setState({ isUnlocked: true, address: { display: "sender" }, balance: null });
  await act(async () => { screen = create(<SendScreen />); });
  const [to, value] = screen.root.findAllByType(TextInput);
  await act(async () => {
    to.props.onChangeText(recipient);
    value.props.onChangeText("9007.199254740993");
  });
});

afterEach(async () => {
  await act(async () => screen.unmount());
});

it("shows both fees and asks again for each increase before sending the original amount", async () => {
  mockSend.mockResolvedValueOnce(higher(initialFee, raisedFee))
    .mockResolvedValueOnce(higher(raisedFee, "100000003"))
    .mockResolvedValueOnce({ status: "sent", txHash: "receipt" });
  await press("Send");
  expect(visibleText()).toContain("Previously approved fee: 0.0001 BTH");
  expect(visibleText()).toContain("Required fee: 0.000100000001 BTH");
  expect(visibleText()).toContain("Payment amount: 9007.199254740993 BTH");
  expect(visibleText()).toContain(recipient);
  expect(mockSend.mock.calls).toEqual([[recipient, amount, initialFee]]);

  await press("Approve fee and send");
  expect(visibleText()).toContain("Previously approved fee: 0.000100000001 BTH");
  expect(visibleText()).toContain("Required fee: 0.000100000003 BTH");
  await press("Approve fee and send");
  expect(mockSend.mock.calls).toEqual([initialFee, raisedFee, "100000003"].map(fee => [recipient, amount, fee]));
  expect(visibleText()).toContain("receipt");
});

it("discards a declined fee and uses the initial ceiling if the user starts again", async () => {
  mockSend.mockResolvedValueOnce(higher(initialFee, raisedFee)).mockResolvedValueOnce({ status: "sent", txHash: "receipt" });
  await press("Send");
  await press("Cancel");
  expect(mockSend).toHaveBeenCalledTimes(1);
  expect(button("Approve fee and send")).toBeUndefined();
  await press("Send");
  expect(mockSend.mock.calls).toEqual([[recipient, amount, initialFee], [recipient, amount, initialFee]]);
});

it("drops a pending approval when the wallet changes", async () => {
  mockSend.mockResolvedValueOnce(higher(initialFee, raisedFee));
  await press("Send");
  await act(async () => { useWalletStore.setState({ address: { display: "next wallet" } }); });
  expect(button("Approve fee and send")).toBeUndefined();
  expect(mockSend).toHaveBeenCalledTimes(1);
});

it("allows only one retry while two approval taps are delivered together", async () => {
  mockSend.mockResolvedValueOnce(higher(initialFee, raisedFee)).mockResolvedValueOnce({ status: "sent", txHash: "receipt" });
  await press("Send");
  const approve = button("Approve fee and send").props.onPress;
  await act(async () => { await Promise.all([approve(), approve()]); });
  expect(mockSend.mock.calls).toEqual([[recipient, amount, initialFee], [recipient, amount, raisedFee]]);
});

it.each([
  higher("999", raisedFee), higher(initialFee, "100000000"), higher(initialFee, "18446744073709551616"),
  higher(initialFee, 100000001),
])("rejects an inconsistent fee reply", async reply => {
  mockSend.mockResolvedValueOnce(reply);
  await press("Send");
  expect(button("Approve fee and send")).toBeUndefined();
  expect(visibleText()).toContain("invalid fee or transaction receipt");
  expect(mockSend).toHaveBeenCalledTimes(1);
});

it("keeps long addresses compact while allowing inspection of the whole recipient", async () => {
  const longAddress = "tbotho://2/" + "a".repeat(4300) + "z".repeat(24);
  const [address] = screen.root.findAllByType(TextInput);
  await act(async () => { address.props.onChangeText(longAddress); });
  mockSend.mockResolvedValueOnce(higher(initialFee, raisedFee));
  await press("Send");
  expect(visibleText()).toContain("Required fee: 0.000100000001 BTH");
  expect(visibleText()).not.toContain(longAddress);
  await press("View full address");
  expect(visibleText()).toContain(longAddress);
  await press("Collapse address");
  expect(visibleText()).not.toContain(longAddress);
  expect(mockSend).toHaveBeenCalledTimes(1);
});
