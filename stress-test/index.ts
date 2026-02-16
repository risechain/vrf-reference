import {
  createPublicClient,
  createWalletClient,
  http,
  parseAbi,
  type Hash,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";
import { defineChain } from "viem";

// Rise testnet chain definition
const riseTestnet = defineChain({
  id: 11155931,
  name: "Rise Testnet",
  nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
  rpcUrls: {
    default: { http: ["https://testnet.riselabs.xyz"] },
  },
});

// Config
const PRIVATE_KEY = process.env.PRIVATE_KEY as `0x${string}`;
const DICE_GAME_ADDRESS = (process.env.DICE_GAME_ADDRESS ||
  "0x986A83b1c82964E9a62944Ea330958a00318ce0c") as `0x${string}`;
const VRF_ADDRESS = (process.env.VRF_ADDRESS ||
  "0xc0d49A572cF25aC3e9ae21B939e8B619b39291Ea") as `0x${string}`;
const NUM_REQUESTS = parseInt(process.env.NUM_REQUESTS || "20");
const RPC_URL = process.env.RPC_URL || "https://testnet.riselabs.xyz";

if (!PRIVATE_KEY) {
  console.error("PRIVATE_KEY environment variable required");
  process.exit(1);
}

const diceGameAbi = parseAbi([
  "function rollDice() external returns (uint256 requestId)",
  "event DiceRollRequested(uint256 indexed requestId, address indexed player)",
]);

const vrfAbi = parseAbi([
  "event RequestFulfilled(uint256 indexed requestId)",
  "event RequestRaised(uint256 indexed requestId, address indexed requester, uint32 numNumbers, uint256 clientSeed)",
]);

const account = privateKeyToAccount(PRIVATE_KEY);

const publicClient = createPublicClient({
  chain: riseTestnet,
  transport: http(RPC_URL),
});

const walletClient = createWalletClient({
  account,
  chain: riseTestnet,
  transport: http(RPC_URL),
});

interface RequestResult {
  index: number;
  requestId?: bigint;
  txHash?: Hash;
  sendTime: number;
  confirmTime?: number;
  fulfillTime?: number;
  error?: string;
}

async function main() {
  console.log(`\n=== VRF Stress Test ===`);
  console.log(`Dice Game: ${DICE_GAME_ADDRESS}`);
  console.log(`VRF: ${VRF_ADDRESS}`);
  console.log(`Sender: ${account.address}`);
  console.log(`Requests: ${NUM_REQUESTS}`);
  console.log();

  // Get starting nonce
  const startNonce = await publicClient.getTransactionCount({
    address: account.address,
  });
  console.log(`Starting nonce: ${startNonce}`);

  // Track results
  const results: RequestResult[] = [];
  const fulfilledSet = new Set<bigint>();

  // Watch for RequestFulfilled events
  const unwatch = publicClient.watchContractEvent({
    address: VRF_ADDRESS,
    abi: vrfAbi,
    eventName: "RequestFulfilled",
    pollingInterval: 500,
    onLogs: (logs) => {
      const now = Date.now();
      for (const log of logs) {
        const requestId = log.args.requestId!;
        fulfilledSet.add(requestId);
        const result = results.find((r) => r.requestId === requestId);
        if (result && !result.fulfillTime) {
          result.fulfillTime = now;
          const latency = result.confirmTime
            ? now - result.confirmTime
            : now - result.sendTime;
          console.log(
            `  [FULFILLED] Request #${requestId} (${latency}ms after confirm)`
          );
        }
      }
    },
  });

  // Send all requests concurrently with pre-assigned nonces
  const batchStart = Date.now();
  console.log(`\nSending ${NUM_REQUESTS} concurrent requests...`);

  const sendPromises = Array.from({ length: NUM_REQUESTS }, async (_, i) => {
    const result: RequestResult = { index: i, sendTime: Date.now() };
    results.push(result);

    try {
      // Each request gets its own nonce to avoid conflicts
      const nonce = startNonce + i;

      const txHash = await walletClient.writeContract({
        address: DICE_GAME_ADDRESS,
        abi: diceGameAbi,
        functionName: "rollDice",
        nonce,
        gas: 200_000n,
      });

      result.txHash = txHash;
      console.log(`  [SENT] Request ${i + 1}/${NUM_REQUESTS} tx=${txHash.slice(0, 10)}... nonce=${nonce}`);

      // Wait for receipt
      const receipt = await publicClient.waitForTransactionReceipt({
        hash: txHash,
        timeout: 30_000,
      });

      result.confirmTime = Date.now();

      // Extract requestId from DiceRollRequested event
      for (const log of receipt.logs) {
        try {
          if (
            log.address.toLowerCase() === DICE_GAME_ADDRESS.toLowerCase() &&
            log.topics[0] ===
              "0x18780105448c100b958c995ee2e3d80c19458c5d027e468f77c9d113f8d0d836"
          ) {
            result.requestId = BigInt(log.topics[1]!);
          }
        } catch {}
      }

      const sendToConfirm = result.confirmTime - result.sendTime;
      console.log(
        `  [CONFIRMED] Request ${i + 1} => ID #${result.requestId} (${sendToConfirm}ms)`
      );
    } catch (err: any) {
      result.error = err.message?.slice(0, 100);
      console.error(`  [ERROR] Request ${i + 1}: ${result.error}`);
    }

    return result;
  });

  // Wait for all sends to complete
  await Promise.all(sendPromises);
  const batchEnd = Date.now();

  console.log(`\nAll ${NUM_REQUESTS} requests sent in ${batchEnd - batchStart}ms`);

  // Wait for fulfillments
  console.log(`\nWaiting for fulfillments (30s timeout)...`);
  const fulfillStart = Date.now();
  const expectedIds = results
    .filter((r) => r.requestId)
    .map((r) => r.requestId!);

  while (Date.now() - fulfillStart < 30_000) {
    const allFulfilled = expectedIds.every((id) => fulfilledSet.has(id));
    if (allFulfilled) {
      console.log("All requests fulfilled!");
      break;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }

  unwatch();

  // Print summary
  console.log(`\n=== Results ===`);
  const successful = results.filter((r) => r.confirmTime);
  const fulfilled = results.filter((r) => r.fulfillTime);
  const failed = results.filter((r) => r.error);

  console.log(`Sent:      ${results.length}`);
  console.log(`Confirmed: ${successful.length}`);
  console.log(`Fulfilled: ${fulfilled.length}`);
  console.log(`Failed:    ${failed.length}`);

  if (successful.length > 0) {
    const confirmLatencies = successful.map(
      (r) => r.confirmTime! - r.sendTime
    );
    confirmLatencies.sort((a, b) => a - b);
    console.log(`\nConfirmation latency (send -> on-chain):`);
    console.log(`  Min:    ${confirmLatencies[0]}ms`);
    console.log(`  Median: ${confirmLatencies[Math.floor(confirmLatencies.length / 2)]}ms`);
    console.log(`  Max:    ${confirmLatencies[confirmLatencies.length - 1]}ms`);
    console.log(`  Avg:    ${Math.round(confirmLatencies.reduce((a, b) => a + b, 0) / confirmLatencies.length)}ms`);
  }

  if (fulfilled.length > 0) {
    const fulfillLatencies = fulfilled.map(
      (r) => r.fulfillTime! - r.sendTime
    );
    fulfillLatencies.sort((a, b) => a - b);
    console.log(`\nFulfillment latency (send -> VRF fulfilled):`);
    console.log(`  Min:    ${fulfillLatencies[0]}ms`);
    console.log(`  Median: ${fulfillLatencies[Math.floor(fulfillLatencies.length / 2)]}ms`);
    console.log(`  Max:    ${fulfillLatencies[fulfillLatencies.length - 1]}ms`);
    console.log(`  Avg:    ${Math.round(fulfillLatencies.reduce((a, b) => a + b, 0) / fulfillLatencies.length)}ms`);

    // Detect stalling: any request taking >3x the median?
    const median = fulfillLatencies[Math.floor(fulfillLatencies.length / 2)];
    const stalled = fulfilled.filter(
      (r) => r.fulfillTime! - r.sendTime > median * 3
    );
    if (stalled.length > 0) {
      console.log(`\n*** STALLING DETECTED ***`);
      console.log(`${stalled.length} requests took >3x median latency:`);
      for (const r of stalled) {
        console.log(`  Request #${r.requestId}: ${r.fulfillTime! - r.sendTime}ms`);
      }
    }
  }

  if (failed.length > 0) {
    console.log(`\nFailed requests:`);
    for (const r of failed) {
      console.log(`  Request ${r.index + 1}: ${r.error}`);
    }
  }

  // Check for unfulfilled
  const unfulfilled = results.filter(
    (r) => r.requestId && !r.fulfillTime
  );
  if (unfulfilled.length > 0) {
    console.log(`\n*** ${unfulfilled.length} UNFULFILLED REQUESTS ***`);
    for (const r of unfulfilled) {
      console.log(`  Request #${r.requestId} (confirmed ${r.confirmTime! - r.sendTime}ms ago)`);
    }
  }

  process.exit(0);
}

main().catch(console.error);
