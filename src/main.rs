use alloy::consensus::Transaction as TransactionTrait;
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
    function execute(address pool_a, address pool_b, uint256 flash_amount, int24 tick_lower, int24 tick_upper, bool zero_for_one, int256 swap_amount);

    // Uniswap V3 pool swap function
    // selector: 0x128acb08
    function swap(address recipient, bool zeroForOne, int256 amountSpecified, uint160 sqrtPriceLimitX96, bytes data) returns (int256 amount0, int256 amount1);

    // Uniswap V3 pool slot0
    // selector: 0x3850c7bd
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
}

// ---------------------------------------------------------------------------
// Uniswap V3 TickMath – compute the tick associated with a sqrt-price.
//
// sqrtPriceX96 = sqrt(1.0001^tick) * 2^96
//   => tick = 2 * ln(sqrtPriceX96 / 2^96) / ln(1.0001)
//
// This skeleton uses f64 for clarity. A production bot should replace this
// with the integer-only TickMath::getTickAtSqrtRatio (Uniswap V3 core).
// ---------------------------------------------------------------------------
mod math {
    use crate::I24;
    use alloy::primitives::{U160, U256};

    // Uniswap V3 tick bounds
    const MIN_TICK: i32 = -887_272;
    const MAX_TICK: i32 = 887_272;
    const MIN_SQRT_RATIO: U160 =
        U160::from_limbs([4_295_128_739, 0, 0]);
    const MAX_SQRT_RATIO: U160 = U160::from_limbs([
        0x5d95_1d52_6398_8d26,
        0xefd1_fc6a_5064_8849,
        0xfffd_8963,
    ]);

    /// Port of `getSqrtRatioAtTick` from Uniswap V3 TickMath.sol.
    fn get_sqrt_ratio_at_tick(tick: i32) -> U160 {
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
        // Lower 3 limbs contain the U160 value
        U160::from_limbs([limbs[0], limbs[1], limbs[2]])
    }

    /// Port of `getTickAtSqrtRatio` from Uniswap V3 TickMath.sol
    /// using binary search over `get_sqrt_ratio_at_tick`.
    pub fn get_tick_at_sqrt_ratio(sqrt_price_x96: U160) -> I24 {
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

        I24::try_from(low).unwrap_or(I24::ZERO)
    }
}

impl JitBot {
    pub async fn new(config: BotConfig) -> eyre::Result<Self> {
        let wallet: PrivateKeySigner = config.private_key.parse()?;
        Ok(Self { wallet, config })
    }

    pub async fn listen_mempool(&self) -> eyre::Result<()> {
        let ws = WsConnect::new(&self.config.ws_url);
        let provider = ProviderBuilder::new().on_ws(ws).await?;

        println!(
            "Listening for pending transactions on {}",
            self.config.ws_url
        );

        let mut stream = provider
            .subscribe_pending_transactions()
            .await?
            .into_stream();

        while let Some(tx_hash) = stream.next().await {
            match provider.get_transaction_by_hash(tx_hash).await {
                Ok(Some(tx)) => {
                    println!("tx: {tx_hash:?} -> to: {:?}", tx.inner.to());

                    if let Some(calldata) =
                        self.evaluate_opportunity(&provider, &tx).await?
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

    pub async fn evaluate_opportunity<T: Transport + Clone>(
        &self,
        provider: &impl Provider<T, Ethereum>,
        tx: &alloy::rpc::types::Transaction,
    ) -> eyre::Result<Option<Vec<u8>>> {
        // ------------------------------------------------------------------
        // 1. Check that the transaction targets one of our tracked pools.
        // ------------------------------------------------------------------
        // TxKind is Option<Address> — Some(pool) or None (contract creation)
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
        let slot0_tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(slot0Call {}.abi_encode());
        let slot0_result = match provider.call(&slot0_tx).await {
            Ok(r) => r,
            Err(_) => return Ok(None),
        };
        let slot0 = match slot0Call::abi_decode_returns(&slot0_result, true) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        };

        let sqrt_price_x96 = slot0.sqrtPriceX96;

        // ------------------------------------------------------------------
        // 4. JIT tick calculation.
        //
        //    We place a limit-order range one tick-spacing wide at the
        //    current price.  When the user's swap crosses this range our
        //    liquidity provides the output tokens, earning the swap fee.
        //
        //    tick_lower = current tick  (rounded down to tick_spacing)
        //    tick_upper = tick_lower + tick_spacing
        // ------------------------------------------------------------------
        const TICK_SPACING: i32 = 10;
        let current_tick: i32 = math::get_tick_at_sqrt_ratio(sqrt_price_x96)
            .try_into()
            .unwrap_or(0);
        let tick_lower = (current_tick / TICK_SPACING) * TICK_SPACING;
        let tick_upper = tick_lower + TICK_SPACING;

        // ------------------------------------------------------------------
        // 5. Determine the flash-loan and swap amounts.
        //
        //    If the user specified a positive amount we borrow that;
        //    otherwise default to 1_000 tokens (18 decimals).
        // ------------------------------------------------------------------
        let amount_specified = swap.amountSpecified;
        let flash_amount = if amount_specified > I256::ZERO {
            U256::try_from(amount_specified).unwrap_or(U256::from(1_000_000_000_000_000_000u128))
        } else {
            U256::from(1_000_000_000_000_000_000u128)
        };
        let swap_amount = amount_specified;

        // ------------------------------------------------------------------
        // 6. Build the execute() calldata and simulate against pending state.
        // ------------------------------------------------------------------
        let calldata = self.build_execute_calldata(
            self.config.pool_a,
            self.config.pool_b,
            flash_amount,
            I24::try_from(tick_lower).unwrap_or(I24::ZERO),
            I24::try_from(tick_upper).unwrap_or(I24::ZERO),
            swap.zeroForOne,
            swap_amount,
        );

        self.simulate_pending(provider, calldata).await
    }

    pub fn build_execute_calldata(
        &self,
        pool_a: Address,
        pool_b: Address,
        flash_amount: U256,
        tick_lower: I24,
        tick_upper: I24,
        zero_for_one: bool,
        swap_amount: I256,
    ) -> Vec<u8> {
        let call = executeCall {
            pool_a,
            pool_b,
            flash_amount,
            tick_lower,
            tick_upper,
            zero_for_one,
            swap_amount,
        };
        call.abi_encode()
    }

    /// Execute an `eth_call` against the **pending** block state to verify our
    /// `execute()` function will succeed after the user's transaction lands.
    ///
    /// If the call reverts the opportunity is discarded; otherwise the calldata
    /// is returned so it can be broadcast.
    pub async fn simulate_pending<T: Transport + Clone>(
        &self,
        provider: &impl Provider<T, Ethereum>,
        calldata: Vec<u8>,
    ) -> eyre::Result<Option<Vec<u8>>> {
        let tx = TransactionRequest::default()
            .with_from(self.wallet.address())
            .with_to(self.config.contract_address)
            .with_input(calldata.clone());

        let result = provider.call(&tx).await;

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

    /// Build, sign and broadcast an EIP-1559 backrun transaction.
    ///
    /// # Signing flow
    ///
    /// 1. Create a fresh HTTP provider against the configured RPC endpoint.
    /// 2. Fetch the chain ID, sender nonce (pending), and current gas prices.
    /// 3. Construct a [`TransactionRequest`] with EIP-1559 fee fields.
    /// 4. Wrap the [`PrivateKeySigner`] in an [`EthereumWallet`] so it can be
    ///    used as a [`NetworkWallet`] — this is how `alloy`'s `TransactionBuilder::build`
    ///    expects the signer.
    /// 5. Call `tx.build(&wallet)` which internally calls
    ///    `NetworkWallet::sign_request` → `build_unsigned` → `sign_transaction_from`
    ///    and returns a [`TxEnvelope`].
    /// 6. Submit the signed envelope via `Provider::send_tx_envelope`.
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

        // Build the EIP-1559 transaction request
        let tx = TransactionRequest::default()
            .with_chain_id(chain_id)
            .with_to(self.config.contract_address)
            .with_input(calldata)
            .with_nonce(nonce)
            .with_max_fee_per_gas(max_fee)
            .with_max_priority_fee_per_gas(max_priority_fee)
            .with_gas_limit(500_000)
            .with_value(U256::ZERO);

        // Wrap the PrivateKeySigner in a NetworkWallet-compatible wrapper
        let wallet = EthereumWallet::from(self.wallet.clone());

        // Build & sign – produce a TxEnvelope ready for broadcast
        let signed_tx = tx
            .build(&wallet)
            .await
            .map_err(|e| eyre::eyre!("Transaction signing failed: {e:?}"))?;

        // Broadcast the signed envelope
        let pending: alloy::providers::PendingTransactionBuilder<_, _> =
            provider.send_tx_envelope(signed_tx).await?;
        let tx_hash = *pending.tx_hash();

        println!("Backrun tx broadcasted: {tx_hash:?}");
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
