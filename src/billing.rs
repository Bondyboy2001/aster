use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{Json, http::header, response::IntoResponse};
use serde::Serialize;
use tokio::{process::Command, sync::Mutex, time::timeout};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Billing {
    allowance: u64,
    used: u64,
    billed: u64,
    checked_at: u64,
}

fn cents(value: &str) -> Option<u64> {
    let n = value.parse::<f64>().ok()? * 100.0;
    (n.is_finite() && n >= 0.0 && n < u64::MAX as f64).then(|| n.round() as u64)
}

fn parse(bytes: &[u8], allowance: &str) -> Option<Billing> {
    let data: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let credits = data["adjustments"]["credits"].as_str()?;
    Some(Billing {
        allowance: cents(allowance)?,
        used: cents(credits.strip_prefix('-').unwrap_or(credits))?,
        billed: cents(data["billed_cost"].as_str()?)?,
        checked_at: SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs(),
    })
}

async fn read() -> Option<Billing> {
    if std::env::var("ASTER_FAKE").as_deref() == Ok("1") {
        return None;
    }
    let mut cmd = Command::new("modal");
    cmd.args(["billing", "summary", "--json"])
        .kill_on_drop(true);
    let result = timeout(Duration::from_secs(10), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !result.status.success() {
        return None;
    }
    let allowance = std::env::var("ASTER_MONTHLY_CREDITS").unwrap_or_else(|_| "30".into());
    parse(&result.stdout, &allowance)
}

pub async fn summary() -> impl IntoResponse {
    // Share a single CLI call across tabs, including when Modal is offline.
    static CACHE: Mutex<Option<(Instant, Option<Billing>)>> = Mutex::const_new(None);
    let mut cache = CACHE.lock().await;
    if cache.is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(60)) {
        let billing = read().await;
        *cache = Some((Instant::now(), billing));
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(cache.and_then(|(_, b)| b)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_applied_credits_and_handles_scientific_zero() {
        let data = br#"{"adjustments":{"credits":"-7.82000000"},"metered_cost":"8.98","billed_cost":"0E-8"}"#;
        let b = parse(data, "30").unwrap();
        assert_eq!((b.allowance, b.used, b.billed), (3000, 782, 0));
        assert!(parse(data, "NaN").is_none());
        assert!(parse(b"{}", "30").is_none());
    }
}
