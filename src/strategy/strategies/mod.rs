//! Built-in example strategies.

mod mean_reversion;
mod momentum;
mod spread;
mod volatility;

pub use mean_reversion::MeanReversionStrategy;
pub use momentum::MomentumStrategy;
pub use spread::SpreadStrategy;
pub use volatility::VolatilityStrategy;
