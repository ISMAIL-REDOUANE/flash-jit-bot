use alloy::consensus::Transaction as TransactionTrait;
use alloy::eips::BlockId;
use alloy::network::{Ethereum, EthereumWallet, TransactionBuilder};
use alloy::primitives::{Address, I256, Signed, TxHash, U256};
use alloy::providers::{Provider, ProviderBuilder, RootProvider};
use alloy::rpc::types::TransactionRequest;
use alloy::signers::local::PrivateKeySigner;
use alloy::sol;
use alloy::sol_types::SolCall;
use alloy::transports::{http::Http, Transport, ws::WsConnect};
use futures_util::StreamExt;

sol! {
    #[allow(missing_docs)]
    function execute(address pool_a, address pool_b, uint256 flash_amount, uint128 liquidity_a, int24 tick_lower_a, int24 tick_upper_a, bool zero_for_one_a, int256 swap_amount_a, int24 tick_lower_b, int24 tick_upper_b, uint128 liquidity_b, bool zero_for_one_b, int256 swap_amount_b);

    // Uniswap V3 pool queries
    function token0() external view returns (address);
    function token1() external view returns (address);
    function tickSpacing() external view returns (int24);
    function liquidity() external view returns (uint128);

    // Uniswap V3 pool swap (selector: 0x128acb08)
    function swap(address recipient, bool zeroForOne, int256 amountSpecified, uint160 sqrtPriceLimitX96, bytes data) returns (int256 amount0, int256 amount1);

    // Uniswap V3 pool slot0 (selector: 0x3850c7bd)
    function slot0() external view returns (uint160 sqrtPriceX96, int24 tick, uint16 observationIndex, uint16 observationCardinality, uint16 observationCardinalityNext, uint8 feeProtocol, bool unlocked);
}

pub type I24 = Signed<24, 1>;

#[derive(Debug, Clone)]
pub struct BotConfig {
    pub rpc_url: String,
    pub ws_url: String,
    pub private_key: String,
    pub contract_address: Address,
    pub pool_a: Address,
    pub pool_b: Address,
}

pub struct JitBot {
    wallet: PrivateKeySigner,
    config: BotConfig,
    pool_a_token0: Address,
    pool_a_token1: Address,
    pool_b_token0: Address,
    pool_b_token1: Address,
}

// ---------------------------------------------------------------------------
// Uniswap V3 TickMath
// ---------------------------------------------------------------------------
mod math {
    use alloy::primitives::{U160, U256};

    const MIN_TICK: i32 = -887_272;
    const MAX_TICK: i32 = 887_272;
    const MIN_SQRT_RATIO: U160 =
        U160::from_limbs([4_295_128_739, 0, 0]);
    const MAX_SQRT_RATIO: U160 = U160::from_limbs([
        0x5d95_1d52_6398_8d26,
        0xefd1_fc6a_5064_8849,
        0xfffd_8963,
    ]);

    const Q96: U256 = U256::from_limbs([0x1_0000_0000, 0, 0, 0]);

    fn u256_to_u128(val: U256) -> u128 {
        let [l0, l1, l2, l3] = val.into_limbs();
        if l2 != 0 || l3 != 0 {
            u128::MAX
        } else {
            (l0 as u128) | ((l1 as u128) << 64)
        }
    }

    pub fn get_sqrt_ratio_at_tick(tick: i32) -> U160 {
        assert!((MIN_TICK..=MAX_TICK).contains(&tick));
        let abs_tick = tick.unsigned_abs();

        let mut ratio: U256 = if abs_tick & 0x1 != 0 {
            U256::from(0xfffcb933bd6fad37aa2d162d1a594001u128)
        } else {
            U256::from(1) << 128
        };

        macro_rules! mul_shift {
            ($cond:expr, $val:expr) => {
                if $cond {
                    ratio = (ratio * U256::from($val)) >> 128;
                }
            };
        }
        mul_shift!(abs_tick & 0x2 != 0, 0xfff97272373d413259a489225e41a1c7u128);
        mul_shift!(abs_tick & 0x4 != 0, 0xfff2e50f5f656932ef12357cf3c2fdccu128);
        mul_shift!(abs_tick & 0x8 != 0, 0xffe5caca7e10e4e61c3624eaa0941cd0u128);
        mul_shift!(abs_tick & 0x10 != 0, 0xffcb9843d60f6159c9db58835c926644u128);
        mul_shift!(abs_tick & 0x20 != 0, 0xff973b41fa98c081472e6896dfb254c0u128);
        mul_shift!(abs_tick & 0x40 != 0, 0xff2ea16466c96a3843ec78b326b52861u128);
        mul_shift!(abs_tick & 0x80 != 0, 0xfe5dee046a99a2a811c461f1969c3053u128);
        mul_shift!(abs_tick & 0x100 != 0, 0xfcbe86c7900a88aedcffc83b479aa3a4u128);
        mul_shift!(abs_tick & 0x200 != 0, 0xf987a7253ac413176f2b074cf7815e54u128);
        mul_shift!(abs_tick & 0x400 != 0, 0xf3392b0822b70005940c7a398e4b70f3u128);
        mul_shift!(abs_tick & 0x800 != 0, 0xe7159475a2c29b7443b29c7fa6e889d9u128);
        mul_shift!(abs_tick & 0x1000 != 0, 0xd097f3bdfd2022b8845ad8f792aa5825u128);
        mul_shift!(abs_tick & 0x2000 != 0, 0xa9f746462f870c45b7a42a65b4a76e1u128);
        mul_shift!(abs_tick & 0x4000 != 0, 0x70d869a156d2a1b890bb3df62baf32f7u128);
        mul_shift!(abs_tick & 0x8000 != 0, 0x31be135f97d08fd981231505542fcfa6u128);
        mul_shift!(abs_tick & 0x10000 != 0, 0x9aa508b5b7a84e1c677de54f3e99bc9u128);
        mul_shift!(abs_tick & 0x20000 != 0, 0x5d6af8dedb81196699c329225ee604u128);
        mul_shift!(abs_tick & 0x40000 != 0, 0x2216e584f5fa1ea926041bedfe98u128);
        mul_shift!(abs_tick & 0x80000 != 0, 0x48a170391f7dc42444e8fa2u128);

        if tick > 0 {
            ratio = U256::MAX / ratio;
        }

        let shifted: U256 = ratio >> 32;
        let limbs = shifted.into_limbs();
        U160::from_limbs([limbs[0], limbs[1], limbs[2]])
    }

    pub fn get_liquidity_for_amount0(
        sqrt_price: U160,
        sqrt_price_upper: U160,
        amount0: U256,
    ) -> u128 {
        let diff = U256::from(sqrt_price_upper) - U256::from(sqrt_price);
        let numerator = U256::from(amount0) * U256::from(sqrt_price) * U256::from(sqrt_price_upper);
        let denom = diff * Q96;
        if denom.is_zero() {
            return 0;
        }
        u256_to_u128(numerator / denom)
    }

    pub fn get_liquidity_for_amount1(
        sqrt_price: U160,
        sqrt_price_lower: U160,
        amount1: U256,
    ) -> u128 {
        let diff = U256::from(sqrt_price) - U256::from(sqrt_price_lower);
        if diff.is_zero() {
            return 0;
        }
        u256_to_u128(U256::from(amount1) * Q96 / diff)
    }

    pub fn get_tick_at_sqrt_ratio(sqrt_price_x96: U160) -> i32 {
        assert!(
            sqrt_price_x96 >= MIN_SQRT_RATIO && sqrt_price_x96 < MAX_SQRT_RATIO
        );

        let mut low = MIN_TICK;
        let mut high = MAX_TICK;

        while low < high {
            let mid = (low + high + 1) / 2;
            if get_sqrt_ratio_at_tick(mid) <= sqrt_price_x96 {
                low = mid;
            } else {
                high = mid - 1;
            }
        }

        low
    }

    /// Max token0/token1 that can be swapped before crossing the boundary tick.
    ///
    /// `boundary_tick` = tickLower for zeroForOne, tickUpper for !zeroForOne.
    ///
    /// zeroForOne (token0 in):
    ///   max_amount = L * (sqrtPrice - sqrtLower) * Q96 / (sqrtPrice * sqrtLower)
    ///
    /// !zeroForOne (token1 in):
    ///   max_amount = L * (sqrtUpper - sqrtPrice) / Q96
    pub fn get_max_amount_in_for_tick(
        liquidity: u128,
        sqrt_price: U160,
        boundary_tick: i32,
        zero_for_one: bool,
    ) -> U256 {
        if liquidity == 0 {
            return U256::ZERO;
        }
        let l = U256::from(liquidity);
        let sp = U256::from(sqrt_price);

        if zero_for_one {
            let sb = U256::from(get_sqrt_ratio_at_tick(boundary_tick));
            if sp <= sb {
                return U256::ZERO;
            }
            let diff = sp - sb;
            let step1 = l * Q96 / sp;
            step1 * diff / sb
        } else {
            let sb = U256::from(get_sqrt_ratio_at_tick(boundary_tick));
            if sb <= sp {
                return U256::ZERO;
            }
            let diff = sb - sp;
            l * diff / Q96
        }
    }
}

impl JitBot {
    pub async fn new(config: BotConfig) -> eyre::Result<Self> {
        let wallet: PrivateKeySigner = config.private_key.parse()?;

        let provider: RootProvider<Http<_>, _> = ProviderBuilder::new()
            .on_http(config.rpc_url.parse()?);

        let pool_a_token0 = Self::fetch_token0(&provider, config.pool_a).await?;
        let pool_a_token1 = Self::fetch_token1(&provider, config.pool_a).await?;
        let pool_b_token0 = Self::fetch_token0(&provider, config.pool_b).await?;
        let pool_b_token1 = Self::fetch_token1(&provider, config.pool_b).await?;

        // Validate that pools share the same two tokens (order may differ)
        let pool_a_set = [pool_a_token0, pool_a_token1];
        let pool_b_set = [pool_b_token0, pool_b_token1];
        if !pool_b_set.iter().all(|t| pool_a_set.contains(t)) {
            eyre::bail!(
                "Pool A and Pool B do not share the same token pair. \
                 Pool A: ({pool_a_token0:?}, {pool_a_token1:?}) \
                 Pool B: ({pool_b_token0:?}, {pool_b_token1:?})"
            );
        }

        println!("Pool A token0={pool_a_token0:?} token1={pool_a_token1:?}");
        println!("Pool B token0={pool_b_token0:?} token1={pool_b_token1:?}");

        Ok(Self { wallet, config, pool_a_token0, pool_a_token1, pool_b_token0, pool_b_token1 })
    }

    async fn fetch_token0<T: Transport + Clone>(
        provider: &impl Provider<T, Ethereum>,
        pool: Address,
    ) -> eyre::Result<Address> {
        let tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(token0Call {}.abi_encode());
        let result = provider.call(&tx).await?;
        let ret = token0Call::abi_decode_returns(&result, true)?;
        Ok(ret._0)
    }

    async fn fetch_token1<T: Transport + Clone>(
        provider: &impl Provider<T, Ethereum>,
        pool: Address,
    ) -> eyre::Result<Address> {
        let tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(token1Call {}.abi_encode());
        let result = provider.call(&tx).await?;
        let ret = token1Call::abi_decode_returns(&result, true)?;
        Ok(ret._0)
    }

    async fn fetch_tick_spacing<T: Transport + Clone>(
        provider: &impl Provider<T, Ethereum>,
        pool: Address,
    ) -> eyre::Result<i32> {
        let tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(tickSpacingCall {}.abi_encode());
        let result = provider.call(&tx).await?;
        let ret = tickSpacingCall::abi_decode_returns(&result, true)?;
        let spacing: i32 = ret._0.try_into().unwrap_or(10);
        Ok(spacing)
    }

    async fn fetch_liquidity<T: Transport + Clone>(
        provider: &impl Provider<T, Ethereum>,
        pool: Address,
    ) -> eyre::Result<u128> {
        let tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(liquidityCall {}.abi_encode());
        let result = provider.call(&tx).await?;
        let ret = liquidityCall::abi_decode_returns(&result, true)?;
        Ok(ret._0)
    }

    pub async fn listen_mempool(&self) -> eyre::Result<()> {
        let ws = WsConnect::new(&self.config.ws_url);
        let provider = ProviderBuilder::new().on_ws(ws).await?;

        println!(
            "Listening for pending transactions on {}",
            self.config.ws_url
        );

        // Fetch tickSpacing for both pools at start (cached — they never change)
        let http_provider: RootProvider<Http<_>, _> = ProviderBuilder::new()
            .on_http(self.config.rpc_url.parse()?);
        let pool_a_spacing = Self::fetch_tick_spacing(&http_provider, self.config.pool_a).await?;
        let pool_b_spacing = Self::fetch_tick_spacing(&http_provider, self.config.pool_b).await?;
        println!("Pool A tickSpacing: {pool_a_spacing}");
        println!("Pool B tickSpacing: {pool_b_spacing}");

        let mut stream = provider
            .subscribe_pending_transactions()
            .await?
            .into_stream();

        while let Some(tx_hash) = stream.next().await {
            match provider.get_transaction_by_hash(tx_hash).await {
                Ok(Some(tx)) => {
                    println!("tx: {tx_hash:?} -> to: {:?}", tx.inner.to());

                    if let Some(calldata) =
                        self.evaluate_opportunity(&provider, &tx, pool_a_spacing, pool_b_spacing).await?
                    {
                        self.send_backrun_tx(calldata).await?;
                    }
                }
                Ok(None) => {
                    println!("tx: {tx_hash:?} -> not found (mined or reorged)");
                }
                Err(e) => {
                    eprintln!("Error fetching tx {tx_hash:?}: {e}");
                }
            }
        }

        Ok(())
    }

    fn compute_ticks(current_tick: i32, spacing: i32) -> (i32, i32) {
        let s = spacing.max(1);
        let lower = (current_tick / s) * s;
        let upper = lower + s;
        (lower, upper)
    }

    /// Determine zeroForOne for any target pool given the user's swap.
    fn resolve_zero_for_one_for_pool(
        &self,
        swap_pool: Address,
        swap_zf: bool,
        target_token0: Address,
        target_token1: Address,
    ) -> bool {
        let token_in = if swap_zf {
            if swap_pool == self.config.pool_a {
                self.pool_a_token0
            } else {
                self.pool_b_token0
            }
        } else {
            if swap_pool == self.config.pool_a {
                self.pool_a_token1
            } else {
                self.pool_b_token1
            }
        };

        if token_in == target_token0 {
            true
        } else if token_in == target_token1 {
            false
        } else {
            swap_zf
        }
    }

    pub async fn evaluate_opportunity<T: Transport + Clone>(
        &self,
        provider: &impl Provider<T, Ethereum>,
        tx: &alloy::rpc::types::Transaction,
        pool_a_spacing: i32,
        pool_b_spacing: i32,
    ) -> eyre::Result<Option<Vec<u8>>> {
        // ------------------------------------------------------------------
        // 1. Check that the transaction targets one of our tracked pools.
        // ------------------------------------------------------------------
        let pool = match tx.inner.to() {
            Some(addr) => addr,
            None => return Ok(None),
        };
        if pool != self.config.pool_a && pool != self.config.pool_b {
            return Ok(None);
        }

        // ------------------------------------------------------------------
        // 2. Decode the Uniswap V3 swap call (selector 0x128acb08).
        // ------------------------------------------------------------------
        let input = tx.inner.input();
        if input.len() < 4 || input[..4] != [0x12, 0x8a, 0xcb, 0x08] {
            return Ok(None);
        }
        let swap = match swapCall::abi_decode(input, true) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };

        // ------------------------------------------------------------------
        // 3. Fetch the current pool state via a static call to slot0().
        // ------------------------------------------------------------------
        let slot0_result = match provider.call(
            &TransactionRequest::default()
                .with_to(pool)
                .with_input(slot0Call {}.abi_encode())
        ).await {
            Ok(r) => r,
            Err(_) => return Ok(None),
        };
        let slot0 = match slot0Call::abi_decode_returns(&slot0_result, true) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };
        let sqrt_price_x96 = slot0.sqrtPriceX96;
        let current_tick: i32 = math::get_tick_at_sqrt_ratio(sqrt_price_x96);

        // ------------------------------------------------------------------
        // 4. JIT tick calculation for Pool A and Pool B.
        // ------------------------------------------------------------------
        let (tick_lower_a, tick_upper_a) = Self::compute_ticks(current_tick, pool_a_spacing);
        let (tick_lower_b, tick_upper_b) = Self::compute_ticks(current_tick, pool_b_spacing);

        // ------------------------------------------------------------------
        // 5. Determine zeroForOne for both pools.
        // ------------------------------------------------------------------
        let pool_a_zero_for_one = self.resolve_zero_for_one_for_pool(
            pool, swap.zeroForOne, self.pool_a_token0, self.pool_a_token1,
        );
        let pool_b_zero_for_one = self.resolve_zero_for_one_for_pool(
            pool, swap.zeroForOne, self.pool_b_token0, self.pool_b_token1,
        );

        // ------------------------------------------------------------------
        // 6. Determine the flash-loan and swap amounts.
        // ------------------------------------------------------------------
        let amount_specified = swap.amountSpecified;
        let mut flash_amount = if amount_specified > I256::ZERO {
            U256::try_from(amount_specified).unwrap_or(U256::from(1_000_000_000_000_000_000u128))
        } else {
            U256::from(1_000_000_000_000_000_000u128)
        };

        // ------------------------------------------------------------------
        // 7. Fetch pool A's current in-range liquidity and cap flash_amount
        //    so the self-swap does not cross the JIT tick boundary.
        // ------------------------------------------------------------------
        let pool_a_liquidity = match Self::fetch_liquidity(provider, self.config.pool_a).await {
            Ok(l) => l,
            Err(_) => return Ok(None),
        };
        let sqrt_price_lower_a = math::get_sqrt_ratio_at_tick(tick_lower_a);
        let sqrt_price_upper_a = math::get_sqrt_ratio_at_tick(tick_upper_a);

        // Compute max swap amount using the pool's current liquidity (conservative).
        // The actual post-mint liquidity = pool_liquidity + our_liquidity, but
        // using only pool_liquidity gives a safe lower bound.
        let max_amount_a = math::get_max_amount_in_for_tick(
            pool_a_liquidity,
            sqrt_price_x96,
            if pool_a_zero_for_one { tick_lower_a } else { tick_upper_a },
            pool_a_zero_for_one,
        );

        if max_amount_a.is_zero() {
            return Ok(None);
        }
        if flash_amount > max_amount_a {
            flash_amount = max_amount_a;
        }

        // ------------------------------------------------------------------
        // 8. Calculate liquidityA for the JIT mint on Pool A.
        // ------------------------------------------------------------------
        let liquidity_a = if pool_a_zero_for_one {
            math::get_liquidity_for_amount0(sqrt_price_x96, sqrt_price_upper_a, flash_amount)
        } else {
            math::get_liquidity_for_amount1(sqrt_price_x96, sqrt_price_lower_a, flash_amount)
        };

        if liquidity_a == 0 {
            return Ok(None);
        }

        // ------------------------------------------------------------------
        // 9. Calculate liquidityB for the JIT mint on Pool B
        //    (using the same flash_amount as a proxy for available tokens).
        // ------------------------------------------------------------------
        let sqrt_price_lower_b = math::get_sqrt_ratio_at_tick(tick_lower_b);
        let sqrt_price_upper_b = math::get_sqrt_ratio_at_tick(tick_upper_b);
        let liquidity_b = if pool_b_zero_for_one {
            math::get_liquidity_for_amount0(sqrt_price_x96, sqrt_price_upper_b, flash_amount)
        } else {
            math::get_liquidity_for_amount1(sqrt_price_x96, sqrt_price_lower_b, flash_amount)
        };

        if liquidity_b == 0 {
            return Ok(None);
        }

        // ------------------------------------------------------------------
        // 10. Build the execute() calldata and simulate against pending state.
        // ------------------------------------------------------------------
        let calldata = self.build_execute_calldata(
            self.config.pool_a,
            self.config.pool_b,
            flash_amount,
            liquidity_a,
            I24::try_from(tick_lower_a).unwrap_or(I24::ZERO),
            I24::try_from(tick_upper_a).unwrap_or(I24::ZERO),
            pool_a_zero_for_one,
            swap.amountSpecified,
            I24::try_from(tick_lower_b).unwrap_or(I24::ZERO),
            I24::try_from(tick_upper_b).unwrap_or(I24::ZERO),
            liquidity_b,
            pool_b_zero_for_one,
            swap.amountSpecified,
        );

        self.simulate_pending(provider, calldata).await
    }

    pub fn build_execute_calldata(
        &self,
        pool_a: Address,
        pool_b: Address,
        flash_amount: U256,
        liquidity_a: u128,
        tick_lower_a: I24,
        tick_upper_a: I24,
        zero_for_one_a: bool,
        swap_amount_a: I256,
        tick_lower_b: I24,
        tick_upper_b: I24,
        liquidity_b: u128,
        zero_for_one_b: bool,
        swap_amount_b: I256,
    ) -> Vec<u8> {
        let call = executeCall {
            pool_a,
            pool_b,
            flash_amount,
            liquidity_a,
            tick_lower_a,
            tick_upper_a,
            zero_for_one_a,
            swap_amount_a,
            tick_lower_b,
            tick_upper_b,
            liquidity_b,
            zero_for_one_b,
            swap_amount_b,
        };
        call.abi_encode()
    }

    pub async fn simulate_pending<T: Transport + Clone>(
        &self,
        provider: &impl Provider<T, Ethereum>,
        calldata: Vec<u8>,
    ) -> eyre::Result<Option<Vec<u8>>> {
        let tx = TransactionRequest::default()
            .with_from(self.wallet.address())
            .with_to(self.config.contract_address)
            .with_input(calldata.clone());

        let result = provider.call(&tx).block(BlockId::Number(alloy::eips::BlockNumberOrTag::Pending)).await;

        match result {
            Ok(_) => {
                println!("Simulation Success - Profit Found!");
                Ok(Some(calldata))
            }
            Err(e) => {
                println!("Simulation Failed: {e}");
                Ok(None)
            }
        }
    }

    pub async fn send_backrun_tx(&self, calldata: Vec<u8>) -> eyre::Result<TxHash> {
        let provider: RootProvider<Http<_>, _> = ProviderBuilder::new()
            .on_http(self.config.rpc_url.parse()?);

        let from = self.wallet.address();
        let chain_id = provider.get_chain_id().await?;
        let nonce = provider
            .get_transaction_count(from)
            .pending()
            .await?;
        let max_priority_fee = provider.get_max_priority_fee_per_gas().await?;
        let gas_price = provider.get_gas_price().await?;
        let max_fee = gas_price + max_priority_fee;

        let estimate_tx = TransactionRequest::default()
            .with_chain_id(chain_id)
            .with_from(from)
            .with_to(self.config.contract_address)
            .with_input(calldata.clone())
            .with_value(U256::ZERO);

        let estimated = provider.estimate_gas(&estimate_tx).await?;
        let estimated_u64: u64 = estimated.try_into().unwrap_or(500_000);
        let gas_limit = estimated_u64
            .saturating_mul(120)
            .saturating_div(100)
            .saturating_add(20_000);

        let tx = TransactionRequest::default()
            .with_chain_id(chain_id)
            .with_to(self.config.contract_address)
            .with_input(calldata)
            .with_nonce(nonce)
            .with_max_fee_per_gas(max_fee)
            .with_max_priority_fee_per_gas(max_priority_fee)
            .with_gas_limit(gas_limit)
            .with_value(U256::ZERO);

        let wallet = EthereumWallet::from(self.wallet.clone());

        let signed_tx = tx
            .build(&wallet)
            .await
            .map_err(|e| eyre::eyre!("Transaction signing failed: {e:?}"))?;

        let pending: alloy::providers::PendingTransactionBuilder<_, _> =
            provider.send_tx_envelope(signed_tx).await?;
        let tx_hash = *pending.tx_hash();

        println!("Backrun tx broadcasted: {tx_hash:?} (gas_limit: {gas_limit})");
        Ok(tx_hash)
    }
}

#[tokio::main]
async fn main() -> eyre::Result<()> {
    dotenvy::dotenv().ok();
    let config = BotConfig {
        rpc_url: std::env::var("RPC_URL")
            .unwrap_or_else(|_| "http://localhost:8545".into()),
        ws_url: std::env::var("WS_URL")
            .unwrap_or_else(|_| "ws://localhost:8545".into()),
        private_key: std::env::var("PRIVATE_KEY")
            .expect("PRIVATE_KEY must be set"),
        contract_address: std::env::var("CONTRACT_ADDRESS")
            .expect("CONTRACT_ADDRESS must be set")
            .parse()?,
        pool_a: std::env::var("POOL_A")
            .expect("POOL_A must be set")
            .parse()?,
        pool_b: std::env::var("POOL_B")
            .expect("POOL_B must be set")
            .parse()?,
    };

    let bot = JitBot::new(config).await?;
    bot.listen_mempool().await?;

    Ok(())
}
