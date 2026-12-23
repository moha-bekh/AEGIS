//! Quantile estimation from the observer's log2 histograms.
//!
//! Bucket rule (`taskwin/v1` header, unit = microseconds, 24 buckets):
//! - bucket 0: `[0, 1) us`
//! - bucket i, 1 <= i <= 22: `[2^(i-1), 2^i) us`
//! - bucket 23: `[2^22 us, +inf)` (open-ended, about 4.2 s and above)
//!
//! Estimator (documented in `docs/phase-02-analysis.md`):
//! 1. target rank `r = q * n` (continuous, `n` = total count);
//! 2. find the first non-empty bucket `i` whose cumulative count reaches `r`;
//! 3. assume observations are spread **uniformly** inside the bucket and interpolate
//!    linearly: `value = lo_i + (r - cum_before_i) / count_i * (hi_i - lo_i)`;
//! 4. if the exact maximum is known (`max_ns`, present for bursts and wake latency) the
//!    upper edge of the bucket holding it is clamped to it, which also closes the
//!    open-ended last bucket; without `max_ns`, the open bucket yields its lower edge
//!    (a lower bound).
//!
//! Error bound: the true quantile lies in the same bucket as the estimate (the bucket is
//! determined exactly by the counts), so the relative error is below a factor 2 for
//! buckets i >= 1 and below 1 us absolute for bucket 0.

pub const BUCKETS: usize = 24;
const US: f64 = 1000.0;

/// Lower edge of bucket `i` in ns.
pub fn bucket_lo_ns(i: usize) -> f64 {
    if i == 0 {
        0.0
    } else {
        (1u64 << (i - 1)) as f64 * US
    }
}

/// Upper edge of bucket `i` in ns (`None` for the open-ended last bucket).
pub fn bucket_hi_ns(i: usize) -> Option<f64> {
    if i + 1 >= BUCKETS {
        None
    } else {
        Some((1u64 << i) as f64 * US)
    }
}

/// Index of the bucket that holds a value of `ns` nanoseconds (used by generators/tests).
pub fn bucket_of_ns(ns: u64) -> usize {
    let us = ns / 1000;
    if us == 0 {
        0
    } else {
        ((64 - us.leading_zeros()) as usize).min(BUCKETS - 1)
    }
}

/// Merged histogram (sum over windows) plus the largest known maximum.
#[derive(Debug, Clone, PartialEq)]
pub struct Hist {
    pub counts: [u64; BUCKETS],
    pub max_ns: Option<u64>,
}

impl Default for Hist {
    fn default() -> Self {
        Hist {
            counts: [0; BUCKETS],
            max_ns: None,
        }
    }
}

impl Hist {
    /// Add a window histogram. Extra buckets beyond `BUCKETS` (other schema version)
    /// are folded into the open-ended last bucket rather than dropped.
    pub fn add(&mut self, counts: &[u64], max_ns: Option<u64>) {
        for (i, &c) in counts.iter().enumerate() {
            self.counts[i.min(BUCKETS - 1)] += c;
        }
        if let Some(m) = max_ns {
            self.max_ns = Some(self.max_ns.map_or(m, |x| x.max(m)));
        }
    }

    pub fn total(&self) -> u64 {
        self.counts.iter().sum()
    }

    /// Estimated q-quantile in ns (0 <= q <= 1); `None` when the histogram is empty.
    pub fn quantile_ns(&self, q: f64) -> Option<f64> {
        let n = self.total();
        if n == 0 {
            return None;
        }
        let q = q.clamp(0.0, 1.0);
        let target = q * n as f64;
        let last_nonempty = self.counts.iter().rposition(|&c| c > 0)?;
        let mut cum = 0u64;
        for (i, &c) in self.counts.iter().enumerate() {
            if c == 0 {
                continue;
            }
            if (cum + c) as f64 >= target || i == last_nonempty {
                let lo = bucket_lo_ns(i);
                let mut hi = bucket_hi_ns(i);
                if let Some(m) = self.max_ns.map(|m| m as f64) {
                    // The max lives in the last non-empty bucket; clamp that edge.
                    if i == last_nonempty && m >= lo {
                        hi = Some(hi.map_or(m, |h| h.min(m)));
                    }
                }
                let hi = hi.unwrap_or(lo);
                let frac = ((target - cum as f64) / c as f64).clamp(0.0, 1.0);
                return Some(lo + frac * (hi - lo));
            }
            cum += c;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(usize, u64)], max: Option<u64>) -> Hist {
        let mut v = [0u64; BUCKETS];
        for &(i, c) in pairs {
            v[i] = c;
        }
        let mut x = Hist::default();
        x.add(&v, max);
        x
    }

    #[test]
    fn bucket_edges_follow_schema_rule() {
        assert_eq!(bucket_lo_ns(0), 0.0);
        assert_eq!(bucket_hi_ns(0), Some(1000.0));
        assert_eq!(bucket_lo_ns(1), 1000.0);
        assert_eq!(bucket_hi_ns(1), Some(2000.0));
        assert_eq!(bucket_lo_ns(10), 512_000.0);
        assert_eq!(bucket_hi_ns(22), Some(4_194_304_000.0));
        assert_eq!(bucket_lo_ns(23), 4_194_304_000.0);
        assert_eq!(bucket_hi_ns(23), None);
        assert_eq!(bucket_of_ns(999), 0);
        assert_eq!(bucket_of_ns(1000), 1);
        assert_eq!(bucket_of_ns(1999), 1);
        assert_eq!(bucket_of_ns(2000), 2);
        assert_eq!(bucket_of_ns(300_000), 9); // 300 us in [256, 512)
        assert_eq!(bucket_of_ns(u64::MAX), 23);
    }

    #[test]
    fn empty_histogram_has_no_quantile() {
        assert_eq!(Hist::default().quantile_ns(0.5), None);
    }

    #[test]
    fn single_bucket_linear_interpolation() {
        // 10 values in [4, 8) us: median at the middle of the bucket.
        let x = h(&[(3, 10)], None);
        assert_eq!(x.quantile_ns(0.5), Some(6000.0));
        assert_eq!(x.quantile_ns(0.0), Some(4000.0));
        assert_eq!(x.quantile_ns(1.0), Some(8000.0));
        // 25th percentile: rank 2.5 of 10 -> 4 + 0.25 * 4 = 5 us.
        assert_eq!(x.quantile_ns(0.25), Some(5000.0));
    }

    #[test]
    fn multi_bucket_rank_lands_in_right_bucket() {
        // 50 in bucket 1 [1,2) us, 50 in bucket 5 [16,32) us.
        let x = h(&[(1, 50), (5, 50)], None);
        // p50: rank 50 == end of bucket 1 -> 2 us.
        assert_eq!(x.quantile_ns(0.5), Some(2000.0));
        // p90: rank 90 -> 40/50 into bucket 5 -> 16 + 0.8 * 16 = 28.8 us.
        assert!((x.quantile_ns(0.9).unwrap() - 28_800.0).abs() < 1e-6);
        // p99: rank 99 -> 49/50 into bucket 5 -> 31.68 us.
        assert!((x.quantile_ns(0.99).unwrap() - 31_680.0).abs() < 1e-6);
    }

    #[test]
    fn max_clamps_upper_edge_and_closes_open_bucket() {
        // All values in [256, 512) us but max seen is 300 us.
        let x = h(&[(9, 4)], Some(300_000));
        assert_eq!(x.quantile_ns(1.0), Some(300_000.0));
        assert_eq!(x.quantile_ns(0.5), Some(278_000.0));
        // Open bucket without max: lower bound.
        let y = h(&[(23, 2)], None);
        assert_eq!(y.quantile_ns(0.99), Some(4_194_304_000.0));
        // Open bucket with max: interpolate up to the max.
        let z = h(&[(23, 2)], Some(5_194_304_000));
        assert_eq!(z.quantile_ns(0.5), Some(4_694_304_000.0));
    }

    #[test]
    fn merging_windows_sums_counts_and_keeps_largest_max() {
        let mut x = Hist::default();
        x.add(&[1, 2], Some(1500));
        x.add(&[0, 1, 0, 0], Some(1200));
        // Longer-than-schema histogram folds into the last bucket.
        let mut long = vec![0u64; 30];
        long[29] = 7;
        x.add(&long, None);
        assert_eq!(x.counts[0], 1);
        assert_eq!(x.counts[1], 3);
        assert_eq!(x.counts[23], 7);
        assert_eq!(x.max_ns, Some(1500));
        assert_eq!(x.total(), 11);
    }

    #[test]
    fn quantile_is_monotone_in_q() {
        let x = h(&[(0, 3), (2, 7), (6, 1), (12, 5)], Some(3_000_000));
        let mut prev = -1.0;
        for k in 0..=100 {
            let v = x.quantile_ns(k as f64 / 100.0).unwrap();
            assert!(v >= prev, "q={k} {v} < {prev}");
            prev = v;
        }
    }
}
