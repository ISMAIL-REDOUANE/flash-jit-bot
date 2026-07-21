// SPDX-License-Identifier: BUSL-1.1
pragma solidity ^0.8.20;

contract FlashJitBot {
    /*
     * Transient Storage Slots (EIP-1153):
     *   0x00  ->  poolA
     *   0x01  ->  poolB
     *   0x02  ->  flashAmount
     *   0x03  ->  tickLowerA
     *   0x04  ->  tickUpperA
     *   0x05  ->  gasStart
     *   0x06  ->  zeroForOneA
     *   0x07  ->  swapAmountA
     *   0x08  ->  liquidityA
     *   0x09  ->  tickLowerB
     *   0x0A  ->  tickUpperB
     *   0x0B  ->  liquidityB
     *   0x0C  ->  zeroForOneB
     *   0x0D  ->  swapAmountB
     */

    fallback() external {
        assembly {
            // ─── Helpers ──────────────────────────────────────────────────

            function _transferToken(token, to, amount) {
                mstore(0x00, shl(224, 0xa9059cbb))
                mstore(0x04, to)
                mstore(0x24, amount)
                let s := call(gas(), token, 0, 0x00, 0x44, 0x00, 0x20)
                if iszero(s) { revert(0, 0) }
                if returndatasize() {
                    if iszero(eq(returndatasize(), 0x20)) { revert(0, 0) }
                    if iszero(eq(mload(0x00), 1)) { revert(0, 0) }
                }
            }

            function _token0(pool) -> tok {
                mstore(0x00, shl(224, 0x0dfe1681))
                let s := staticcall(gas(), pool, 0x00, 0x04, 0x00, 0x20)
                if iszero(s) { revert(0, 0) }
                tok := mload(0x00)
            }

            function _token1(pool) -> tok {
                mstore(0x00, shl(224, 0xd21220a7))
                let s := staticcall(gas(), pool, 0x00, 0x04, 0x00, 0x20)
                if iszero(s) { revert(0, 0) }
                tok := mload(0x00)
            }

            // ─── Selector router ─────────────────────────────────────────

            let selector := shr(224, calldataload(0))
            switch selector

            // ═══════════════════════════════════════════════════════════════
            // uniswapV3MintCallback(uint256,uint256,bytes)
            // ═══════════════════════════════════════════════════════════════
            case 0xd3487997 {
                let poolA := tload(0x00)
                let poolB := tload(0x01)
                let caller_ := caller()
                if iszero(or(eq(caller_, poolA), eq(caller_, poolB))) { revert(0, 0) }

                let amount0Owed := calldataload(4)
                let amount1Owed := calldataload(36)

                let t0 := _token0(caller_)
                let t1 := _token1(caller_)

                if amount0Owed { _transferToken(t0, caller_, amount0Owed) }
                if amount1Owed { _transferToken(t1, caller_, amount1Owed) }
            }

            // ═══════════════════════════════════════════════════════════════
            // uniswapV3SwapCallback(int256,int256,bytes)
            // ═══════════════════════════════════════════════════════════════
            case 0xfa461e33 {
                let poolA := tload(0x00)
                let poolB := tload(0x01)
                let caller_ := caller()
                if iszero(or(eq(caller_, poolA), eq(caller_, poolB))) { revert(0, 0) }

                let amount0Delta := calldataload(4)
                let amount1Delta := calldataload(36)

                let t0 := _token0(caller_)
                let t1 := _token1(caller_)

                if sgt(amount0Delta, 0) { _transferToken(t0, caller_, amount0Delta) }
                if sgt(amount1Delta, 0) { _transferToken(t1, caller_, amount1Delta) }
            }

            // ═══════════════════════════════════════════════════════════════
            // uniswapV3FlashCallback(uint256,uint256,bytes)
            // ═══════════════════════════════════════════════════════════════
            case 0xe9cbafb0 {
                let base := mload(0x40)

                mstore(base,      tload(0x00))   // poolA
                mstore(add(base, 0x20), tload(0x01))  // poolB
                mstore(add(base, 0x40), tload(0x02))  // flashAmt
                mstore(add(base, 0x60), tload(0x03))  // tickLowA
                mstore(add(base, 0x80), tload(0x04))  // tickHighA
                mstore(add(base, 0xA0), tload(0x05))  // gasStart
                mstore(add(base, 0xC0), tload(0x06))  // zeroForOneA
                mstore(add(base, 0xE0), tload(0x07))  // swapAmtA
                mstore(add(base, 0x100), tload(0x08))  // liquidityA
                mstore(add(base, 0x120), tload(0x09))  // tickLowB
                mstore(add(base, 0x140), tload(0x0A))  // tickHighB
                mstore(add(base, 0x160), tload(0x0B))  // liquidityB
                mstore(add(base, 0x180), tload(0x0C))  // zeroForOneB
                mstore(add(base, 0x1A0), tload(0x0D))  // swapAmtB
                mstore(add(base, 0x1C0), calldataload(4))   // fee0
                mstore(add(base, 0x1E0), calldataload(36))  // fee1

                let ptr := add(base, 0x200)

                // =========================================================
                // Step A: JIT Mint — PoolA.mint(address,int24,int24,uint128,bytes)
                // =========================================================
                mstore(ptr,           shl(224, 0x3c8a7d8d))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0x60)))
                mstore(add(ptr, 0x44), mload(add(base, 0x80)))
                mstore(add(ptr, 0x64), mload(add(base, 0x100)))
                mstore(add(ptr, 0x84), 0xA0)
                mstore(add(ptr, 0xA4), 0)

                if iszero(call(gas(), mload(add(base, 0x00)), 0, ptr, 0xC4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step B: Self-Swap — PoolA.swap(address,bool,int256,uint160,bytes)
                // =========================================================
                mstore(ptr,           shl(224, 0x128acb08))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0xC0)))
                mstore(add(ptr, 0x44), mload(add(base, 0xE0)))
                mstore(add(ptr, 0x64), 0)
                mstore(add(ptr, 0x84), 0xA0)
                mstore(add(ptr, 0xA4), 0)

                if iszero(call(gas(), mload(add(base, 0x00)), 0, ptr, 0xC4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step C: Burn & Collect — PoolA
                // =========================================================
                mstore(ptr,           shl(224, 0xa34123a7))
                mstore(add(ptr, 0x04), mload(add(base, 0x60)))
                mstore(add(ptr, 0x24), mload(add(base, 0x80)))
                mstore(add(ptr, 0x44), 0xffffffffffffffffffffffffffffffff)

                if iszero(call(gas(), mload(add(base, 0x00)), 0, ptr, 0x64, 0, 0)) {
                    revert(0, 0)
                }

                mstore(ptr,           shl(224, 0x4f1eb3d8))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0x60)))
                mstore(add(ptr, 0x44), mload(add(base, 0x80)))
                mstore(add(ptr, 0x64), 0xffffffffffffffffffffffffffffffff)
                mstore(add(ptr, 0x84), 0xffffffffffffffffffffffffffffffff)

                if iszero(call(gas(), mload(add(base, 0x00)), 0, ptr, 0xA4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step D: JIT Mint — PoolB.mint(address,int24,int24,uint128,bytes)
                // =========================================================
                mstore(ptr,           shl(224, 0x3c8a7d8d))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0x120)))
                mstore(add(ptr, 0x44), mload(add(base, 0x140)))
                mstore(add(ptr, 0x64), mload(add(base, 0x160)))
                mstore(add(ptr, 0x84), 0xA0)
                mstore(add(ptr, 0xA4), 0)

                if iszero(call(gas(), mload(add(base, 0x20)), 0, ptr, 0xC4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step E: Self-Swap — PoolB.swap(address,bool,int256,uint160,bytes)
                // =========================================================
                mstore(ptr,           shl(224, 0x128acb08))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0x180)))
                mstore(add(ptr, 0x44), mload(add(base, 0x1A0)))
                mstore(add(ptr, 0x64), 0)
                mstore(add(ptr, 0x84), 0xA0)
                mstore(add(ptr, 0xA4), 0)

                if iszero(call(gas(), mload(add(base, 0x20)), 0, ptr, 0xC4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step F: Burn & Collect — PoolB
                // =========================================================
                mstore(ptr,           shl(224, 0xa34123a7))
                mstore(add(ptr, 0x04), mload(add(base, 0x120)))
                mstore(add(ptr, 0x24), mload(add(base, 0x140)))
                mstore(add(ptr, 0x44), 0xffffffffffffffffffffffffffffffff)

                if iszero(call(gas(), mload(add(base, 0x20)), 0, ptr, 0x64, 0, 0)) {
                    revert(0, 0)
                }

                mstore(ptr,           shl(224, 0x4f1eb3d8))
                mstore(add(ptr, 0x04), address())
                mstore(add(ptr, 0x24), mload(add(base, 0x120)))
                mstore(add(ptr, 0x44), mload(add(base, 0x140)))
                mstore(add(ptr, 0x64), 0xffffffffffffffffffffffffffffffff)
                mstore(add(ptr, 0x84), 0xffffffffffffffffffffffffffffffff)

                if iszero(call(gas(), mload(add(base, 0x20)), 0, ptr, 0xA4, 0, 0)) {
                    revert(0, 0)
                }

                // =========================================================
                // Step G: Repay Flashswap — transfer fees to Pool B
                // =========================================================
                {
                    let poolB := mload(add(base, 0x20))
                    let t0B := _token0(poolB)
                    let t1B := _token1(poolB)
                    let fee0Val := mload(add(base, 0x1C0))
                    let fee1Val := mload(add(base, 0x1E0))

                    if fee0Val { _transferToken(t0B, poolB, fee0Val) }
                    if fee1Val { _transferToken(t1B, poolB, fee1Val) }
                }

                // =========================================================
                // Step H: Coinbase Bribe
                // =========================================================
                {
                    let gasLeft := gas()
                    let gasUsed := sub(mload(add(base, 0xA0)), gasLeft)
                    let gasCost := mul(gasUsed, gasprice())
                    let bal := selfbalance()
                    if gt(gasCost, bal) { gasCost := bal }
                    if gasCost {
                        pop(call(gas(), coinbase(), gasCost, 0, 0, 0, 0))
                    }
                }
            }

            default { revert(0, 0) }
        }
    }

    function execute(
        address poolA,
        address poolB,
        uint256 flashAmount,
        uint128 liquidityA,
        int24 tickLowerA,
        int24 tickUpperA,
        bool zeroForOneA,
        int256 swapAmountA,
        int24 tickLowerB,
        int24 tickUpperB,
        uint128 liquidityB,
        bool zeroForOneB,
        int256 swapAmountB
    ) external {
        assembly {
            tstore(0x05, gas())
            tstore(0x00, poolA)
            tstore(0x01, poolB)
            tstore(0x02, flashAmount)
            tstore(0x03, tickLowerA)
            tstore(0x04, tickUpperA)
            tstore(0x06, zeroForOneA)
            tstore(0x07, swapAmountA)
            tstore(0x08, liquidityA)
            tstore(0x09, tickLowerB)
            tstore(0x0A, tickUpperB)
            tstore(0x0B, liquidityB)
            tstore(0x0C, zeroForOneB)
            tstore(0x0D, swapAmountB)

            let ptr := mload(0x40)

            mstore(ptr,          shl(224, 0x490e6cbc))
            mstore(add(ptr, 4),  address())
            mstore(add(ptr, 36), flashAmount)
            mstore(add(ptr, 68), 0)
            mstore(add(ptr, 100), 0x80)
            mstore(add(ptr, 132), 0)

            if iszero(call(gas(), poolB, 0, ptr, 0xA4, 0, 0)) { revert(0, 0) }
        }
    }
}
