#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# ═══════════════════════════════════════════════════════════════════════════════
# Configuration
# ═══════════════════════════════════════════════════════════════════════════════
ANVIL_PORT=8545
ANVIL_RPC="http://127.0.0.1:$ANVIL_PORT"

# Default Anvil account #0 (10_000 ETH — for local testing only)
PRIVATE_KEY="0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80"
SENDER="0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266"

# Pool A — Aerodrome Slipstream WETH/USDC (Uniswap V3–style)
POOL_A="0xb2cc224c1c9fee385f8ad6a55b4d94e92359dc59"
# Pool B — Uniswap V3 WETH/USDC 0.3 %
POOL_B="0x6c561b446416e1a00e8e93e221854d6ea4171372"

# WETH on Base
WETH="0x4200000000000000000000000000000000000006"

# ═══════════════════════════════════════════════════════════════════════════════
# Helpers
# ═══════════════════════════════════════════════════════════════════════════════
cleanup() {
    echo ""
    echo "=== Cleanup ==="
    if [ -n "${ANVIL_PID:-}" ]; then
        kill "$ANVIL_PID" 2>/dev/null || true
        echo "Anvil (PID $ANVIL_PID) stopped."
    fi
}
trap cleanup EXIT INT TERM

# ═══════════════════════════════════════════════════════════════════════════════
echo ""
echo "================================================================================"
echo "  FlashJIT Bot — Local Test Environment"
echo "================================================================================"
echo ""

# ── Prerequisites ──────────────────────────────────────────────────────────────
command -v anvil >/dev/null 2>&1 || { echo "ERROR: 'anvil' not found. Install Foundry: https://book.getfoundry.sh"; exit 1; }
command -v forge >/dev/null 2>&1 || { echo "ERROR: 'forge' not found. Install Foundry: https://book.getfoundry.sh"; exit 1; }
command -v cast  >/dev/null 2>&1 || { echo "ERROR: 'cast' not found. Install Foundry: https://book.getfoundry.sh";  exit 1; }

# ── Kill leftover anvil ────────────────────────────────────────────────────────
if command -v lsof &>/dev/null; then
    if lsof -ti:"$ANVIL_PORT" &>/dev/null; then
        echo "  [*] Killing existing process on port $ANVIL_PORT ..."
        lsof -ti:"$ANVIL_PORT" | xargs kill -9 2>/dev/null || true
        sleep 1
    fi
fi

# ═══════════════════════════════════════════════════════════════════════════════
# 1. Start Anvil (forked from Base Mainnet)
# ═══════════════════════════════════════════════════════════════════════════════
echo "  [1/4] Starting Anvil (forking Base mainnet) …"
echo "        RPC → $ANVIL_RPC"
echo "        PID → "
anvil \
    --fork-url "https://mainnet.base.org" \
    --chain-id 8453 \
    --port "$ANVIL_PORT" \
    --block-time 2 \
    --silent &
ANVIL_PID=$!
echo "               $ANVIL_PID"

# Wait for Anvil to be ready
for i in $(seq 1 10); do
    if cast bn --rpc-url "$ANVIL_RPC" &>/dev/null; then
        break
    fi
    sleep 1
done
echo "        Block number: $(cast bn --rpc-url "$ANVIL_RPC")"
echo ""

# ═══════════════════════════════════════════════════════════════════════════════
# 2. Compile & deploy FlashJitBot
# ═══════════════════════════════════════════════════════════════════════════════
echo "  [2/4] Compiling FlashJitBot …"
forge build --quiet
echo "        Compilation OK."

echo "  [2/4] Deploying FlashJitBot …"
DEPLOY_OUTPUT=$(forge create \
    --rpc-url "$ANVIL_RPC" \
    --private-key "$PRIVATE_KEY" \
    "contracts/FlashJitBot.sol:FlashJitBot" 2>&1)
echo "$DEPLOY_OUTPUT"

CONTRACT_ADDRESS=$(echo "$DEPLOY_OUTPUT" | grep "Deployed to" | awk '{print $3}')
if [ -z "$CONTRACT_ADDRESS" ]; then
    echo "ERROR: Could not extract deployed address from forge create output."
    exit 1
fi
echo "        Contract: $CONTRACT_ADDRESS"
echo ""

# ═══════════════════════════════════════════════════════════════════════════════
# 3. Write .env
# ═══════════════════════════════════════════════════════════════════════════════
echo "  [3/4] Writing .env …"
cat > .env <<- EOF
RPC_URL=$ANVIL_RPC
WS_URL=ws://127.0.0.1:$ANVIL_PORT
PRIVATE_KEY=$PRIVATE_KEY
CONTRACT_ADDRESS=$CONTRACT_ADDRESS
POOL_A=$POOL_A
POOL_B=$POOL_B
EOF
echo "        .env created."
echo ""

# ═══════════════════════════════════════════════════════════════════════════════
# 4. Print instructions
# ═══════════════════════════════════════════════════════════════════════════════
echo "  [4/4] Environment ready!"
echo ""
echo "================================================================================"
echo "  NEXT STEPS"
echo "================================================================================"
echo ""
echo "  Terminal 2 — Start the bot:"
echo "    cd $(pwd)"
echo "    cargo run --release"
echo ""
echo "  Terminal 3 — Send a bait swap (after the bot is listening):"
echo ""
echo "    # 1. Wrap 0.005 ETH → WETH"
echo "    cast send $WETH \\"
echo "      --rpc-url $ANVIL_RPC \\"
echo "      --private-key $PRIVATE_KEY \\"
echo "      --value \$(cast to-wei 0.005) \\"
echo "      \"deposit()\""
echo ""
echo "    # 2. Approve Pool A"
echo "    cast send $WETH \\"
echo "      --rpc-url $ANVIL_RPC \\"
echo "      --private-key $PRIVATE_KEY \\"
echo "      \"approve(address,uint256)\" \\"
echo "      $POOL_A \$(cast to-wei 0.005)"
echo ""
echo "    # 3. Swap 0.005 WETH → USDC on Pool A"
echo "    cast send $POOL_A \\"
echo "      --rpc-url $ANVIL_RPC \\"
echo "      --private-key $PRIVATE_KEY \\"
echo "      \"swap(address,bool,int256,uint160,bytes)\" \\"
echo "      $SENDER true \$(cast to-wei 0.005) 0 0x"
echo ""
echo "================================================================================"
echo "  To stop: press Ctrl+C (or run: kill $ANVIL_PID)"
echo "================================================================================"
echo ""

# Keep the script alive so Anvil stays running
wait "$ANVIL_PID"
