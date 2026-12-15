-- Dividend-adjusted closes of the comparison funds, so their growth includes reinvested dividends.
-- Adjusted history shifts with every payout, so the daily job rewrites the whole series.
CREATE TABLE benchmark_prices (
    symbol TEXT NOT NULL,
    date   DATE NOT NULL,
    close  NUMERIC(24,8) NOT NULL,
    PRIMARY KEY (symbol, date)
);
