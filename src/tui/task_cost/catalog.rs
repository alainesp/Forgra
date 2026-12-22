use super::TokenRates;

pub(super) const fn uncached(input: f64, output: f64) -> TokenRates {
    TokenRates::without_cached_input(input, output)
}
pub(super) const fn cached(input: f64, read: f64, output: f64) -> TokenRates {
    TokenRates::new(input, read, output)
}
pub(super) const fn cached_write(input: f64, read: f64, write: f64, output: f64) -> TokenRates {
    TokenRates::new(input, read, output).with_cache_write(write)
}
pub(super) const fn writes(
    input: f64,
    read: f64,
    short_write: f64,
    long_write: f64,
    output: f64,
) -> TokenRates {
    TokenRates::with_cache_writes(input, read, short_write, long_write, output)
}
pub(super) const fn writes_5m_1h(
    input: f64,
    read: f64,
    short_write: f64,
    long_write: f64,
    output: f64,
) -> TokenRates {
    TokenRates::with_cache_writes(input, read, short_write, long_write, output)
        .with_cache_write_retention(super::CacheWriteRetention::FiveMinutesOneHour)
}
