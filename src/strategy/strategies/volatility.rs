//! Volatility breakout strategy.
//!
//! Trades breakouts when price exceeds volatility-based bands (Bollinger-style).
//! Enters on band breaks and exits when price reverts toward the mean.

use crate::error::Result;
use crate::state::OrderSide;
use crate::strategy::{
    ParameterDef, ParameterType, ParameterValue, Signal, SignalStrength, SignalType, Strategy,
    StrategyConfig, StrategyContext, StrategyMetadata,
};
use async_trait::async_trait;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;

/// Volatility breakout strategy.
///
/// Computes historical volatility (standard deviation of returns) from price
/// history, then generates signals when price breaks beyond volatility bands.
/// Positions are exited when price reverts back inside the bands.
#[derive(Debug)]
pub struct VolatilityStrategy {
    /// Number of periods for volatility calculation.
    lookback_periods: usize,
    /// Number of standard deviations for entry bands.
    entry_std_devs: Decimal,
    /// Number of standard deviations for exit (proximity to mean).
    exit_std_devs: Decimal,
    /// Base position size in USDC.
    position_size: Decimal,
    /// Minimum volatility to trade (skip flat markets).
    min_volatility: Decimal,
    /// Maximum volatility cap (skip chaotic markets).
    max_volatility: Decimal,
    /// Minimum market volume.
    min_volume: Decimal,
    /// Stop loss percentage.
    stop_loss_pct: Decimal,
    /// Take profit percentage.
    take_profit_pct: Decimal,
    /// Tracked positions.
    positions: HashMap<String, VolatilityPosition>,
}

#[derive(Debug, Clone)]
struct VolatilityPosition {
    entry_price: Decimal,
    side: OrderSide,
    stop_loss: Decimal,
    take_profit: Decimal,
}

impl VolatilityStrategy {
    /// Create a new volatility strategy with default parameters.
    pub fn new() -> Self {
        Self {
            lookback_periods: 20,
            entry_std_devs: dec!(2.0),
            exit_std_devs: dec!(0.5),
            position_size: dec!(10),
            min_volatility: dec!(0.02),
            max_volatility: dec!(0.50),
            min_volume: dec!(500),
            stop_loss_pct: dec!(0.15),
            take_profit_pct: dec!(0.25),
            positions: HashMap::new(),
        }
    }

    /// Set the lookback period.
    pub fn with_lookback_periods(mut self, periods: usize) -> Self {
        self.lookback_periods = periods;
        self
    }

    /// Set the entry standard deviations.
    pub fn with_entry_std_devs(mut self, std_devs: Decimal) -> Self {
        self.entry_std_devs = std_devs;
        self
    }

    /// Set the exit standard deviations.
    pub fn with_exit_std_devs(mut self, std_devs: Decimal) -> Self {
        self.exit_std_devs = std_devs;
        self
    }

    /// Set the position size.
    pub fn with_position_size(mut self, size: Decimal) -> Self {
        self.position_size = size;
        self
    }

    /// Set the minimum volatility threshold.
    pub fn with_min_volatility(mut self, min: Decimal) -> Self {
        self.min_volatility = min;
        self
    }

    /// Set the maximum volatility cap.
    pub fn with_max_volatility(mut self, max: Decimal) -> Self {
        self.max_volatility = max;
        self
    }

    /// Set the stop loss percentage.
    pub fn with_stop_loss(mut self, pct: Decimal) -> Self {
        self.stop_loss_pct = pct;
        self
    }

    /// Set the take profit percentage.
    pub fn with_take_profit(mut self, pct: Decimal) -> Self {
        self.take_profit_pct = pct;
        self
    }

    /// Calculate historical volatility (standard deviation of returns).
    fn calculate_volatility(
        &self,
        ctx: &StrategyContext,
        condition_id: &str,
    ) -> Option<Decimal> {
        let history = ctx.get_price_history(condition_id)?;
        if history.len() < self.lookback_periods + 1 {
            return None;
        }

        // Calculate returns over the lookback window
        let start = history.len() - self.lookback_periods;
        let mut returns = Vec::with_capacity(self.lookback_periods);

        for i in start..history.len() {
            let prev_price = history[i - 1].price;
            if prev_price.is_zero() {
                continue;
            }
            let ret = (history[i].price - prev_price) / prev_price;
            returns.push(ret);
        }

        if returns.is_empty() {
            return None;
        }

        let count = Decimal::from(returns.len());
        let mean: Decimal = returns.iter().copied().sum::<Decimal>() / count;

        let variance: Decimal = returns
            .iter()
            .map(|r| {
                let diff = *r - mean;
                diff * diff
            })
            .sum::<Decimal>()
            / count;

        // Convert to f64 for sqrt, then back to Decimal
        let variance_f64: f64 = variance.to_string().parse().ok()?;
        let std_dev_f64 = variance_f64.sqrt();

        Decimal::try_from(std_dev_f64).ok()
    }

    /// Calculate volatility bands: (sma, upper_band, lower_band).
    fn calculate_bands(
        &self,
        ctx: &StrategyContext,
        condition_id: &str,
    ) -> Option<(Decimal, Decimal, Decimal)> {
        let sma = ctx.sma(condition_id, self.lookback_periods)?;
        let volatility = self.calculate_volatility(ctx, condition_id)?;

        let band_width = volatility * self.entry_std_devs * sma;
        let upper = sma + band_width;
        let lower = sma - band_width;

        Some((sma, upper, lower))
    }

    fn check_stop_loss_take_profit(
        &self,
        position: &VolatilityPosition,
        current_price: Decimal,
    ) -> Option<SignalType> {
        match position.side {
            OrderSide::Buy => {
                if current_price <= position.stop_loss {
                    Some(SignalType::StopLoss)
                } else if current_price >= position.take_profit {
                    Some(SignalType::TakeProfit)
                } else {
                    None
                }
            }
            OrderSide::Sell => {
                if current_price >= position.stop_loss {
                    Some(SignalType::StopLoss)
                } else if current_price <= position.take_profit {
                    Some(SignalType::TakeProfit)
                } else {
                    None
                }
            }
        }
    }
}

impl Default for VolatilityStrategy {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Strategy for VolatilityStrategy {
    fn name(&self) -> &str {
        "volatility"
    }

    fn metadata(&self) -> StrategyMetadata {
        StrategyMetadata {
            name: "Volatility Breakout".to_string(),
            description:
                "Trades breakouts beyond volatility bands, entering on extremes and exiting on mean reversion"
                    .to_string(),
            version: "1.0.0".to_string(),
            author: Some("Clobster".to_string()),
            tags: vec![
                "volatility".to_string(),
                "breakout".to_string(),
                "statistical".to_string(),
            ],
        }
    }

    async fn initialize(&mut self, config: &StrategyConfig) -> Result<()> {
        if let Some(n) = config
            .parameters
            .get("lookback_periods")
            .and_then(|v| v.as_u64())
        {
            self.lookback_periods = n as usize;
        }
        if let Some(n) = config
            .parameters
            .get("entry_std_devs")
            .and_then(|v| v.as_f64())
        {
            self.entry_std_devs = Decimal::try_from(n).unwrap_or(self.entry_std_devs);
        }
        if let Some(n) = config
            .parameters
            .get("exit_std_devs")
            .and_then(|v| v.as_f64())
        {
            self.exit_std_devs = Decimal::try_from(n).unwrap_or(self.exit_std_devs);
        }
        if let Some(n) = config
            .parameters
            .get("position_size")
            .and_then(|v| v.as_f64())
        {
            self.position_size = Decimal::try_from(n).unwrap_or(self.position_size);
        }
        if let Some(n) = config
            .parameters
            .get("min_volatility")
            .and_then(|v| v.as_f64())
        {
            self.min_volatility = Decimal::try_from(n).unwrap_or(self.min_volatility);
        }
        if let Some(n) = config
            .parameters
            .get("max_volatility")
            .and_then(|v| v.as_f64())
        {
            self.max_volatility = Decimal::try_from(n).unwrap_or(self.max_volatility);
        }
        if let Some(n) = config
            .parameters
            .get("min_volume")
            .and_then(|v| v.as_f64())
        {
            self.min_volume = Decimal::try_from(n).unwrap_or(self.min_volume);
        }
        if let Some(n) = config
            .parameters
            .get("stop_loss_pct")
            .and_then(|v| v.as_f64())
        {
            self.stop_loss_pct = Decimal::try_from(n).unwrap_or(self.stop_loss_pct);
        }
        if let Some(n) = config
            .parameters
            .get("take_profit_pct")
            .and_then(|v| v.as_f64())
        {
            self.take_profit_pct = Decimal::try_from(n).unwrap_or(self.take_profit_pct);
        }

        Ok(())
    }

    #[allow(clippy::collapsible_if)] // Intentionally avoiding let-chains for stable Rust
    fn evaluate(&mut self, ctx: &StrategyContext) -> Vec<Signal> {
        let mut signals = Vec::new();

        for market in ctx.active_markets() {
            // Skip low volume markets
            if market.volume_24h < self.min_volume {
                continue;
            }

            let Some(current_price) = market.yes_price() else {
                continue;
            };

            let token_id = market.token_ids.first().cloned().unwrap_or_default();

            // Check existing position for stop loss / take profit
            if let Some(position) = self.positions.get(&market.condition_id) {
                if let Some(exit_type) =
                    self.check_stop_loss_take_profit(position, current_price)
                {
                    let strength = match exit_type {
                        SignalType::StopLoss => SignalStrength::VeryStrong,
                        SignalType::TakeProfit => SignalStrength::Strong,
                        _ => SignalStrength::Medium,
                    };

                    let reason = match exit_type {
                        SignalType::StopLoss => format!(
                            "Stop loss triggered at {:.4} (entry: {:.4})",
                            current_price, position.entry_price
                        ),
                        SignalType::TakeProfit => format!(
                            "Take profit triggered at {:.4} (entry: {:.4})",
                            current_price, position.entry_price
                        ),
                        _ => String::new(),
                    };

                    let exit_side = match position.side {
                        OrderSide::Buy => OrderSide::Sell,
                        OrderSide::Sell => OrderSide::Buy,
                    };

                    let signal = match exit_side {
                        OrderSide::Buy => Signal::buy(
                            market.condition_id.clone(),
                            token_id.clone(),
                            self.position_size,
                        ),
                        OrderSide::Sell => Signal::sell(
                            market.condition_id.clone(),
                            token_id.clone(),
                            self.position_size,
                        ),
                    }
                    .with_strategy(self.name())
                    .with_type(exit_type)
                    .with_strength(strength)
                    .with_price(current_price)
                    .with_reason(reason);

                    signals.push(signal);
                    continue;
                }
            }

            // Calculate volatility and bands
            let Some(volatility) = self.calculate_volatility(ctx, &market.condition_id) else {
                continue;
            };

            // Skip if volatility is outside acceptable range
            if volatility < self.min_volatility || volatility > self.max_volatility {
                continue;
            }

            let Some((sma, upper_band, lower_band)) =
                self.calculate_bands(ctx, &market.condition_id)
            else {
                continue;
            };

            // Check for exit on mean reversion (existing position)
            if let Some(position) = self.positions.get(&market.condition_id) {
                let exit_band_width = volatility * self.exit_std_devs * sma;
                let deviation = (current_price - sma).abs();

                if deviation <= exit_band_width {
                    let exit_side = match position.side {
                        OrderSide::Buy => OrderSide::Sell,
                        OrderSide::Sell => OrderSide::Buy,
                    };

                    let signal = match exit_side {
                        OrderSide::Buy => Signal::buy(
                            market.condition_id.clone(),
                            token_id.clone(),
                            self.position_size,
                        ),
                        OrderSide::Sell => Signal::sell(
                            market.condition_id.clone(),
                            token_id.clone(),
                            self.position_size,
                        ),
                    }
                    .with_strategy(self.name())
                    .with_type(SignalType::Exit)
                    .with_strength(SignalStrength::Medium)
                    .with_price(current_price)
                    .with_reason(format!(
                        "Mean reversion exit: price {:.4} returned to SMA {:.4} (vol: {:.4})",
                        current_price, sma, volatility
                    ));

                    signals.push(signal);
                }
                continue;
            }

            // Look for new entry signals (no existing position)
            if current_price < lower_band {
                // Price below lower band - buy (expect reversion up)
                let stop_loss = current_price * (Decimal::ONE - self.stop_loss_pct);
                let take_profit = current_price * (Decimal::ONE + self.take_profit_pct);

                let band_breach = (lower_band - current_price) / sma;
                let strength = if band_breach > volatility {
                    SignalStrength::Strong
                } else {
                    SignalStrength::Medium
                };

                let signal = Signal::buy(
                    market.condition_id.clone(),
                    token_id.clone(),
                    self.position_size,
                )
                .with_strategy(self.name())
                .with_type(SignalType::Entry)
                .with_strength(strength)
                .with_price(current_price)
                .with_stop_loss(stop_loss)
                .with_take_profit(take_profit)
                .with_reason(format!(
                    "Volatility breakout buy: price {:.4} below lower band {:.4} (SMA: {:.4}, vol: {:.4})",
                    current_price, lower_band, sma, volatility
                ));

                signals.push(signal);
            } else if current_price > upper_band {
                // Price above upper band - sell (expect reversion down)
                let stop_loss = current_price * (Decimal::ONE + self.stop_loss_pct);
                let take_profit = current_price * (Decimal::ONE - self.take_profit_pct);

                let band_breach = (current_price - upper_band) / sma;
                let strength = if band_breach > volatility {
                    SignalStrength::Strong
                } else {
                    SignalStrength::Medium
                };

                let signal = Signal::sell(
                    market.condition_id.clone(),
                    token_id.clone(),
                    self.position_size,
                )
                .with_strategy(self.name())
                .with_type(SignalType::Entry)
                .with_strength(strength)
                .with_price(current_price)
                .with_stop_loss(stop_loss)
                .with_take_profit(take_profit)
                .with_reason(format!(
                    "Volatility breakout sell: price {:.4} above upper band {:.4} (SMA: {:.4}, vol: {:.4})",
                    current_price, upper_band, sma, volatility
                ));

                signals.push(signal);
            }
        }

        signals
    }

    fn on_signal_executed(&mut self, signal: &Signal, success: bool) {
        if !success {
            return;
        }

        match signal.signal_type {
            SignalType::Entry => {
                let entry_price = signal.price.unwrap_or(Decimal::ZERO);
                let (stop_loss, take_profit) = match signal.side {
                    OrderSide::Buy => (
                        entry_price * (Decimal::ONE - self.stop_loss_pct),
                        entry_price * (Decimal::ONE + self.take_profit_pct),
                    ),
                    OrderSide::Sell => (
                        entry_price * (Decimal::ONE + self.stop_loss_pct),
                        entry_price * (Decimal::ONE - self.take_profit_pct),
                    ),
                };

                self.positions.insert(
                    signal.market_id.clone(),
                    VolatilityPosition {
                        entry_price,
                        side: signal.side,
                        stop_loss,
                        take_profit,
                    },
                );
            }
            SignalType::Exit | SignalType::StopLoss | SignalType::TakeProfit => {
                self.positions.remove(&signal.market_id);
            }
            _ => {}
        }
    }

    fn parameters(&self) -> HashMap<String, ParameterDef> {
        let mut params = HashMap::new();

        params.insert(
            "lookback_periods".to_string(),
            ParameterDef {
                name: "lookback_periods".to_string(),
                description: "Number of periods for volatility calculation".to_string(),
                param_type: ParameterType::Integer,
                default: ParameterValue::Integer(20),
                min: Some(ParameterValue::Integer(5)),
                max: Some(ParameterValue::Integer(100)),
                allowed_values: None,
            },
        );

        params.insert(
            "entry_std_devs".to_string(),
            ParameterDef {
                name: "entry_std_devs".to_string(),
                description: "Standard deviations for entry band".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(2.0),
                min: Some(ParameterValue::Float(0.5)),
                max: Some(ParameterValue::Float(4.0)),
                allowed_values: None,
            },
        );

        params.insert(
            "exit_std_devs".to_string(),
            ParameterDef {
                name: "exit_std_devs".to_string(),
                description: "Standard deviations for exit (proximity to mean)".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(0.5),
                min: Some(ParameterValue::Float(0.1)),
                max: Some(ParameterValue::Float(2.0)),
                allowed_values: None,
            },
        );

        params.insert(
            "position_size".to_string(),
            ParameterDef {
                name: "position_size".to_string(),
                description: "Base position size in USDC".to_string(),
                param_type: ParameterType::Decimal,
                default: ParameterValue::Decimal(Decimal::from(10)),
                min: Some(ParameterValue::Decimal(Decimal::from(1))),
                max: Some(ParameterValue::Decimal(Decimal::from(1000))),
                allowed_values: None,
            },
        );

        params.insert(
            "min_volatility".to_string(),
            ParameterDef {
                name: "min_volatility".to_string(),
                description: "Minimum volatility to trade (skip flat markets)".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(0.02),
                min: Some(ParameterValue::Float(0.001)),
                max: Some(ParameterValue::Float(0.20)),
                allowed_values: None,
            },
        );

        params.insert(
            "max_volatility".to_string(),
            ParameterDef {
                name: "max_volatility".to_string(),
                description: "Maximum volatility cap (skip chaotic markets)".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(0.50),
                min: Some(ParameterValue::Float(0.10)),
                max: Some(ParameterValue::Float(1.0)),
                allowed_values: None,
            },
        );

        params.insert(
            "min_volume".to_string(),
            ParameterDef {
                name: "min_volume".to_string(),
                description: "Minimum market volume required for trading".to_string(),
                param_type: ParameterType::Decimal,
                default: ParameterValue::Decimal(Decimal::from(500)),
                min: Some(ParameterValue::Decimal(Decimal::from(0))),
                max: Some(ParameterValue::Decimal(Decimal::from(100000))),
                allowed_values: None,
            },
        );

        params.insert(
            "stop_loss_pct".to_string(),
            ParameterDef {
                name: "stop_loss_pct".to_string(),
                description: "Stop loss percentage".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(0.15),
                min: Some(ParameterValue::Float(0.02)),
                max: Some(ParameterValue::Float(0.50)),
                allowed_values: None,
            },
        );

        params.insert(
            "take_profit_pct".to_string(),
            ParameterDef {
                name: "take_profit_pct".to_string(),
                description: "Take profit percentage".to_string(),
                param_type: ParameterType::Float,
                default: ParameterValue::Float(0.25),
                min: Some(ParameterValue::Float(0.05)),
                max: Some(ParameterValue::Float(1.0)),
                allowed_values: None,
            },
        );

        params
    }

    fn set_parameter(&mut self, name: &str, value: ParameterValue) -> Result<()> {
        match name {
            "lookback_periods" => {
                self.lookback_periods = value
                    .as_i64()
                    .ok_or_else(|| crate::Error::invalid_input("Expected integer"))?
                    as usize;
            }
            "entry_std_devs" => {
                self.entry_std_devs = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "exit_std_devs" => {
                self.exit_std_devs = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "position_size" => {
                self.position_size = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "min_volatility" => {
                self.min_volatility = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "max_volatility" => {
                self.max_volatility = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "min_volume" => {
                self.min_volume = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "stop_loss_pct" => {
                self.stop_loss_pct = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            "take_profit_pct" => {
                self.take_profit_pct = value
                    .as_decimal()
                    .ok_or_else(|| crate::Error::invalid_input("Expected decimal"))?;
            }
            _ => return Err(crate::Error::invalid_input("Unknown parameter")),
        }
        Ok(())
    }
}
