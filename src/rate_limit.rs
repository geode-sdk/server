use std::{
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    time::{Duration, Instant},
};

use moka::{future::Cache, ops::compute::Op, policy::EvictionPolicy};

#[derive(Clone)]
pub struct RateLimiter<K>
where
    K: Hash + Eq + Send + Sync + 'static,
{
    store: Cache<K, RateLimitEntry>,
    max_attempts: u64,
    window_size: Duration,
}

const IP_CAPACITY: u64 = 100_000;
const EMAIL_CAPACITY: u64 = 100_000;
const DEVELOPER_CAPACITY: u64 = 10_000;

// TODO: if we start adding more rate limits we should probably rework this :)
#[derive(Clone)]
pub struct RateLimiters {
    pub login_per_ip: RateLimiter<IpKey>,
    pub login_per_email: RateLimiter<String>,
    pub password_check_per_developer: RateLimiter<i32>,
    pub totp_check_per_developer: RateLimiter<i32>,
    pub forgot_password_per_ip: RateLimiter<IpKey>,
    pub register_per_ip: RateLimiter<IpKey>,
    pub register_per_email: RateLimiter<String>,
    pub email_change_per_developer: RateLimiter<i32>,
}

impl Default for RateLimiters {
    fn default() -> Self {
        Self {
            login_per_ip: RateLimiter::new(Duration::from_mins(1), 10, IP_CAPACITY),
            login_per_email: RateLimiter::new(Duration::from_mins(15), 20, EMAIL_CAPACITY),
            password_check_per_developer: RateLimiter::new(
                Duration::from_mins(15),
                5,
                DEVELOPER_CAPACITY,
            ),
            totp_check_per_developer: RateLimiter::new(
                Duration::from_mins(15),
                5,
                DEVELOPER_CAPACITY,
            ),
            forgot_password_per_ip: RateLimiter::new(Duration::from_hours(1), 5, IP_CAPACITY),
            register_per_ip: RateLimiter::new(Duration::from_hours(1), 5, IP_CAPACITY),
            register_per_email: RateLimiter::new(Duration::from_hours(1), 3, EMAIL_CAPACITY),
            email_change_per_developer: RateLimiter::new(
                Duration::from_mins(30),
                5,
                DEVELOPER_CAPACITY,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IpKey(IpAddr);

impl From<IpAddr> for IpKey {
    fn from(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            // private networks *should* only be /64, so just take the upper 64 bits
            IpAddr::V6(v6) => IpKey(IpAddr::V6(Ipv6Addr::from_bits(
                v6.to_bits() & (u128::MAX << 64),
            ))),
            v4 => IpKey(v4),
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum RateLimitError {
    #[error("too many attempts, retry in {}s", ceil_secs(.0))]
    TooManyAttempts(Duration),
}

impl RateLimitError {
    pub fn retry_after_secs(&self) -> u64 {
        match self {
            RateLimitError::TooManyAttempts(retry_after) => ceil_secs(retry_after),
        }
    }
}

fn ceil_secs(duration: &Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

#[derive(Copy, Clone, Debug)]
struct RateLimitEntry {
    window_start: Instant,
    count: u64,
}

impl<K> RateLimiter<K>
where
    K: Hash + Eq + Send + Sync + 'static,
{
    pub fn new(window_size: Duration, max_attempts: u64, max_capacity: u64) -> Self {
        Self {
            store: Cache::builder()
                .max_capacity(max_capacity)
                .eviction_policy(EvictionPolicy::lru())
                .time_to_live(window_size)
                .build(),
            max_attempts,
            window_size,
        }
    }

    pub async fn attempt(&self, key: K) -> Result<(), RateLimitError> {
        self.attempt_at(key, Instant::now()).await
    }

    async fn attempt_at(&self, key: K, time: Instant) -> Result<(), RateLimitError> {
        self.store
            .entry(key)
            .and_try_compute_with(|value| {
                let op = if let Some(entry) = value {
                    let value = entry.into_value();
                    let window_end = value.window_start + self.window_size;
                    let current_window_size = time.duration_since(value.window_start);

                    if current_window_size >= self.window_size {
                        Ok(Op::Put(RateLimitEntry {
                            count: 1,
                            window_start: time,
                        }))
                    } else if value.count + 1 > self.max_attempts {
                        Err(RateLimitError::TooManyAttempts(
                            window_end.duration_since(time),
                        ))
                    } else {
                        Ok(Op::Put(RateLimitEntry {
                            count: value.count + 1,
                            window_start: value.window_start,
                        }))
                    }
                } else {
                    // very rare edge case, scary
                    if self.max_attempts == 0 {
                        Err(RateLimitError::TooManyAttempts(self.window_size))
                    } else {
                        Ok(Op::Put(RateLimitEntry {
                            count: 1,
                            window_start: time,
                        }))
                    }
                };
                std::future::ready(op)
            })
            .await?;

        Ok(())
    }

    pub async fn reset(&self, key: &K) {
        self.store.invalidate(key).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Duration = Duration::from_secs(60);

    fn limiter(max_attempts: u64) -> RateLimiter<&'static str> {
        RateLimiter::new(WINDOW, max_attempts, 100)
    }

    fn retry_after(result: Result<(), RateLimitError>) -> Option<Duration> {
        match result {
            Ok(()) => None,
            Err(RateLimitError::TooManyAttempts(retry_after)) => Some(retry_after),
        }
    }

    #[tokio::test]
    async fn allows_exactly_max_attempts() {
        let limiter = limiter(3);
        let t0 = Instant::now();

        for i in 0..3 {
            assert!(limiter.attempt_at("key", t0).await.is_ok(), "attempt {i}");
        }
        assert!(limiter.attempt_at("key", t0).await.is_err());
    }

    #[tokio::test]
    async fn reset_clears_only_that_key() {
        let limiter = limiter(1);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        limiter.attempt_at("other", t0).await.unwrap();
        assert!(limiter.attempt_at("key", t0).await.is_err());

        limiter.reset(&"key").await;

        assert!(limiter.attempt_at("key", t0).await.is_ok());
        assert!(limiter.attempt_at("other", t0).await.is_err());
    }

    #[tokio::test]
    async fn reset_of_unknown_key_is_noop() {
        let limiter = limiter(1);
        limiter.reset(&"missing").await;
        assert!(limiter.attempt_at("missing", Instant::now()).await.is_ok());
    }

    #[tokio::test]
    async fn retry_after_is_remaining_window() {
        let limiter = limiter(1);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        let result = limiter
            .attempt_at("key", t0 + Duration::from_secs(20))
            .await;

        assert_eq!(retry_after(result), Some(Duration::from_secs(40)));
    }

    #[tokio::test]
    async fn still_limited_just_before_window_end() {
        let limiter = limiter(1);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        let result = limiter
            .attempt_at("key", t0 + WINDOW - Duration::from_millis(1))
            .await;

        assert_eq!(retry_after(result), Some(Duration::from_millis(1)));
    }

    #[tokio::test]
    async fn window_resets_exactly_at_boundary() {
        let limiter = limiter(2);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        limiter.attempt_at("key", t0).await.unwrap();
        assert!(limiter.attempt_at("key", t0).await.is_err());

        let t1 = t0 + WINDOW;
        limiter.attempt_at("key", t1).await.unwrap();
        limiter.attempt_at("key", t1).await.unwrap();
        assert!(limiter.attempt_at("key", t1).await.is_err());
    }

    #[tokio::test]
    async fn window_is_anchored_at_first_attempt() {
        let limiter = limiter(2);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        limiter
            .attempt_at("key", t0 + Duration::from_secs(50))
            .await
            .unwrap();

        let result = limiter
            .attempt_at("key", t0 + Duration::from_secs(55))
            .await;
        assert_eq!(retry_after(result), Some(Duration::from_secs(5)));

        assert!(limiter.attempt_at("key", t0 + WINDOW).await.is_ok());
    }

    #[tokio::test]
    async fn rejected_attempts_do_not_count() {
        let limiter = limiter(1);
        let t0 = Instant::now();

        limiter.attempt_at("key", t0).await.unwrap();
        for secs in [10, 20, 30, 59] {
            let at = t0 + Duration::from_secs(secs);
            assert!(limiter.attempt_at("key", at).await.is_err(), "at {secs}s");
        }

        assert!(limiter.attempt_at("key", t0 + WINDOW).await.is_ok());
    }

    #[tokio::test]
    async fn keys_are_independent() {
        let limiter = limiter(1);
        let t0 = Instant::now();

        limiter.attempt_at("a", t0).await.unwrap();
        assert!(limiter.attempt_at("a", t0).await.is_err());
        assert!(limiter.attempt_at("b", t0).await.is_ok());
    }

    #[tokio::test]
    async fn zero_max_attempts_rejects_everything() {
        let limiter = limiter(0);
        let t0 = Instant::now();

        assert_eq!(
            retry_after(limiter.attempt_at("key", t0).await),
            Some(WINDOW)
        );
        assert!(limiter.attempt_at("key", t0 + WINDOW).await.is_err());
    }

    #[tokio::test]
    async fn earlier_time_does_not_panic() {
        let limiter = limiter(1);
        let t0 = Instant::now() + Duration::from_secs(10);

        limiter.attempt_at("key", t0).await.unwrap();
        let result = limiter.attempt_at("key", t0 - Duration::from_secs(5)).await;

        assert_eq!(retry_after(result), Some(Duration::from_secs(65)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_attempts_respect_limit() {
        let limiter = std::sync::Arc::new(limiter(5));
        let t0 = Instant::now();

        let tasks: Vec<_> = (0..50)
            .map(|_| {
                let limiter = limiter.clone();
                tokio::spawn(async move { limiter.attempt_at("key", t0).await.is_ok() })
            })
            .collect();

        let mut allowed = 0;
        for task in tasks {
            if task.await.unwrap() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, 5);
    }

    #[test]
    fn ipv4_key_is_exact() {
        let a: IpAddr = "203.0.113.7".parse().unwrap();
        let b: IpAddr = "203.0.113.8".parse().unwrap();
        assert_ne!(IpKey::from(a), IpKey::from(b));
    }

    #[test]
    fn ipv6_key_is_masked_to_64() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(IpKey::from(a), IpKey::from(b));
        assert_ne!(IpKey::from(a), IpKey::from(other));
    }

    #[test]
    fn mapped_ipv6_key_matches_ipv4() {
        let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
        let v4: IpAddr = "203.0.113.7".parse().unwrap();
        assert_eq!(IpKey::from(mapped), IpKey::from(v4));
    }

    #[test]
    fn retry_after_secs_rounds_up() {
        let err = RateLimitError::TooManyAttempts(Duration::from_millis(1));
        assert_eq!(err.retry_after_secs(), 1);
        let err = RateLimitError::TooManyAttempts(Duration::from_secs(40));
        assert_eq!(err.retry_after_secs(), 40);
    }

    #[test]
    fn error_message_rounds_up() {
        let err = RateLimitError::TooManyAttempts(Duration::from_millis(39_500));
        assert_eq!(err.to_string(), "too many attempts, retry in 40s");

        let err = RateLimitError::TooManyAttempts(Duration::from_secs(40));
        assert_eq!(err.to_string(), "too many attempts, retry in 40s");
    }
}
