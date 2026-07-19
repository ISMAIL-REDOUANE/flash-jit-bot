#!/usr/bin/env bash
set -euo pipefail

# ═══════════════════════════════════════════════════════════════════════════════
# trigger_test.sh — Send a bait swap to trigger the FlashJIT bot.
#
# Prerequisite: Anvil must be running (see start_anvil_test.sh).
# ═══════════════════════════════════════════════════════════════════════════════

RPC_URL="${RPC_URL:-http://127.0.0.1:8545}"
PRIVATE_KEY="${PRIVATE_KEY:-0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80}"
SENDER="${SENDER:-0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266}"

# Pool A — Aerodrome Slipstream WETH/USDC (Uniswap V3–style)
POOL_A="${POOL_A:-0xb2cc224c1c9fee385f8ad6a55b4d94e92359dc59}"
# WETH on Base
WETH="${WETH:-0x4200000000000000000000000000000000000006}"

SWAP_AMOUNT=$(cast to-wei 0.005)   # 0.005 WETH

echo ""
echo "================================================================================"
echo "  Trigger Test — Bait Swap"
echo "================================================================================"
echo ""
echo "  RPC:      $RPC_URL"
echo "  Sender:   $SENDER"
echo "  Pool A:   $POOL_A"
echo "  Amount:   0.005 WETH ($SWAP_AMOUNT wei)"
echo ""

# ── 1. Wrap ETH → WETH ─────────────────────────────────────────────────────────
echo "  [1/3] Wrapping 0.005 ETH → WETH …"
cast send "$WETH" \
    --rpc-url "$RPC_URL" \
    --private-key "$PRIVATE_KEY" \
    --value "$SWAP_AMOUNT" \
    "deposit()" > /dev/null
echo "        Done."
echo ""

sleep 1

# ── 2. Approve Pool A to pull WETH ────────────────────────────────────────────
echo "  [2/3] Approving Pool A to spend WETH …"
cast send "$WETH" \
    --rpc-url "$RPC_URL" \
    --private-key "$PRIVATE_KEY" \
    "approve(address,uint256)" \
    "$POOL_A" "$SWAP_AMOUNT" > /dev/null
echo "        Done."
echo ""

sleep 1

# ── 3. Swap 0.005 WETH → USDC on Pool A ──────────────────────────────────────
echo "  [3/3] Swapping 0.005 WETH → USDC on Pool A …"
TX_HASH=$(cast send "$POOL_A" \
    --rpc-url "$RPC_URL" \
    --private-key "$PRIVATE_KEY" \
    "swap(address,bool,int256,uint160,bytes)" \
    "$SENDER" \
    true \
    "$SWAP_AMOUNT" \
    0 \
    0x)
echo "        Tx sent: $TX_HASH"
echo ""

echo "================================================================================"
echo "  Bait swap submitted!"
echo "  Check the bot's terminal for simulation and backrun output."
echo "================================================================================"
