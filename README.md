# FlashJIT MEV Bot — Base L2

Flash-funded **Just-In-Time liquidity** backrunner for Uniswap V3–style
pools on **Base Mainnet**.

| Property | Detail |
|---|---|
| Strategy | Flash-swap from pool B → add JIT liquidity on pool A → capture swap fee |
| Slippage | **Zero** — the bot atomically mints and burns within the same block |
| Bribe | Coinbase bribe (priority gas auction) to land the bundle first |
| Stack | Rust (off-chain sim) + Yul (on-chain execution, EIP-1153 transient storage) |

---

## Prerequisites

- **Rust** (edition 2021, via [rustup](https://rustup.rs/))
- **Foundry** (anvil, forge, cast — via [foundryup](https://book.getfoundry.sh/))
- **Git Bash** (Windows) or standard bash (Linux/macOS)

---

## Local Testing Guide

Run the following in **three separate terminals**.

### Terminal 1 — Start Anvil (forked from Base)

```bash
bash start_anvil_test.sh
```

This script will:

1. Kill any existing process on port 8545
2. Start `anvil --fork-url https://mainnet.base.org --chain-id 8453 --block-time 2`
3. Compile and deploy `FlashJitBot.sol` via `forge create`
4. Write a `.env` file with the deployed contract address and pool config
5. Print instructions for the next steps

The script stays alive to keep Anvil running. Press `Ctrl+C` to stop.

### Terminal 2 — Run the bot

```bash
cargo run --release
```

The bot will:

1. Connect to the local Anvil WebSocket endpoint (from `.env`)
2. Subscribe to pending transactions
3. Decode Uniswap V3 `swap` calls on `POOL_A` or `POOL_B`
4. Fetch the pool's current `slot0` state
5. Compute JIT tick range using TickMath
6. Simulate the backrun against pending state
7. If profitable, broadcast the `execute()` transaction to `FlashJitBot`

### Terminal 3 — Send a bait swap

```bash
bash trigger_test.sh
```

This script automates the three-step bait:

| Step | Action | Tx target |
|---|---|---|
| 1 | Wrap 0.005 ETH → WETH | `WETH.deposit()` |
| 2 | Approve Pool A | `WETH.approve(POOL_A, 0.005 WETH)` |
| 3 | Swap 0.005 WETH → USDC | `POOL_A.swap(...)` |

Each step waits 1 second for the previous transaction to be mined.

---

## Expected Output

### Terminal 2 (bot)

```
Listening for pending transactions on ws://127.0.0.1:8545
tx: 0x... -> to: Some(0xb2cc224c1c9fee385f8ad6a55b4d94e92359dc59)
Backrun tx broadcasted: 0x...
```

- **"tx: … -> to: …"** — The bot detected a swap on a tracked pool.
- **"Backrun tx broadcasted"** — The simulation succeeded and the bot submitted the backrun.

If you see neither, check that `.env` contains the correct `CONTRACT_ADDRESS` and pool addresses, and that the trigger script is sending to the same `POOL_A`.

---

## Architecture Summary

```
┌──────────────────────────────────────────────────────────┐
│                   Rust Off-Chain Bot                      │
│                                                          │
│  listen_mempool()                                         │
│    └─ WS subscribe → decode swap (selector 0x128acb08)   │
│                                                          │
│  evaluate_opportunity()                                   │
│    ├─ slot0() static call → sqrtPriceX96, tick            │
│    ├─ TickMath → tick_lower / tick_upper (spacing = 10)   │
│    ├─ build_execute_calldata(pool_a, pool_b, flash, ...)  │
│    └─ simulate_pending() → provider.call(&tx)             │
│                                                          │
│  send_backrun_tx()                                        │
│    └─ sign + broadcast execute() to FlashJitBot           │
└──────────────────┬───────────────────────────────────────┘
                   │
                   ▼
┌──────────────────────────────────────────────────────────┐
│              FlashJitBot (Yul / EIP-1153)                 │
│                                                          │
│  execute(poolA, poolB, flashAmt, tickLow, tickHigh, ...)  │
│    ├─ tstore() all params to transient storage             │
│    ├─ poolB.flash() — borrow flashAmt                     │
│    │   └─ flashCallback()                                  │
│    │       ├─ poolA.mint() — JIT liquidity                 │
│    │       ├─ poolA.swap()  — capture fee                 │
│    │       ├─ poolA.burn() + collect()                    │
│    │       └─ repay poolB flash + coinbase bribe          │
│    └─ (callbacks use tload/tstore for reentrancy safety)  │
└──────────────────────────────────────────────────────────┘
```

### On-chain contract (`FlashJitBot.sol`)

- Written entirely in Yul assembly with a `fallback()` router.
- Uses **EIP-1153 transient storage** (`tstore`/`tload`) for reentrancy-safe parameter passing between callbacks.
- **Flow:** Flash-swap from `poolB` → JIT mint on `poolA` → self-swap through the user's trade → burn & collect fees → repay flash loan → bribe coinbase.

### Off-chain bot (`src/main.rs`)

- Monitors the mempool via **WebSocket** for pending `swap()` calls.
- On each detected swap:
  1. Decodes the swap parameters (`swapCall` via `alloy::sol!`).
  2. Calls `poolA.slot0()` to get the current sqrt price and tick.
  3. Computes the JIT range `[tick_lower, tick_upper]` with tick spacing 10.
  4. Builds the `execute()` calldata for `FlashJitBot`.
  5. **Simulates** the backrun against pending state with `provider.call()`.
  6. If the simulation succeeds (no revert), signs and broadcasts the transaction.
- Math module implements **TickMath** (`get_sqrt_ratio_at_tick` / `get_tick_at_sqrt_ratio`) using Uniswap V3's exact integer algorithm — no floating-point.
