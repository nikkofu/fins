use super::*;

pub fn trading(t: Time) -> bool {
    matches!(t.hour()*100+t.minute(),930..=1130|1300..=1500)
}
pub fn fresh(t: Time, ts: Time) -> bool {
    date(t) == date(ts)
        && trading(t)
        && trading(ts)
        && ts <= t + Duration::seconds(10)
        && t - ts < Duration::minutes(5)
}
pub fn schedule(t: Time, open: bool, known: bool, base: u64) -> (&'static str, u64) {
    let (label, cadence) = timing(t, open, known, base);
    (label, cadence.delay(0, 0))
}

#[derive(Clone, Copy)]
pub struct Timing {
    period: u64,
    to_boundary: u64,
}

impl Timing {
    // The period starts with collection. The clock boundary is calculated
    // at capture time, so only work after capture can consume that budget.
    pub fn delay(self, collection_s: u64, after_capture_s: u64) -> u64 {
        self.period
            .saturating_sub(collection_s)
            .min(self.to_boundary)
            .saturating_sub(after_capture_s)
            .max(10)
    }
}

pub fn timing(t: Time, open: bool, known: bool, base: u64) -> (&'static str, Timing) {
    let minute = t.hour() * 60 + t.minute();
    let (label, interval, boundary) = match minute {
        _ if known && !open => ("休市", 3600, 1440),
        0..=539 => ("夜间", 3600, 540),
        540..=569 => ("盘前", 600, 570),
        570..=690 => ("上午盘", base, 691),
        691..=779 => ("午休", 900, 780),
        780..=899 => ("下午盘", base, 900),
        900..=929 => ("收盘核验", base, 930),
        _ => ("盘后", 1800, 1440),
    };
    let remaining = ((boundary - minute) * 60 - t.second()) as u64;
    (
        label,
        Timing {
            period: interval.max(base),
            to_boundary: remaining,
        },
    )
}
// A failed request after wake should not inherit the previous overnight sleep.
// Bound retries by the next Shanghai session boundary and the configured pace.
#[derive(Default)]
pub struct Retry {
    failures: u32,
    phase: Option<&'static str>,
}
impl Retry {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn failed(&mut self, t: Time, base: u64, quota: bool) -> u64 {
        let (phase, _) = schedule(t, true, false, base);
        if self.phase != Some(phase) {
            self.reset();
        }
        self.phase = Some(phase);
        if quota {
            let seconds = 86400 - u64::from(t.num_seconds_from_midnight());
            return seconds.clamp(10, 3600);
        }
        let ceiling = match phase {
            "盘前" => 600,
            "上午盘" | "下午盘" | "收盘核验" => 900,
            "午休" => 900,
            _ => 3600,
        };
        let delay = base
            .saturating_mul(1_u64 << self.failures.min(6))
            .min(ceiling.max(base));
        self.failures = self.failures.saturating_add(1);
        let (_, until_boundary) = schedule(t, true, false, 86400);
        delay.min(until_boundary)
    }
}
// Accept only a fully validated watchlist. Hot reload never enables AI or changes strategy settings.
fn update_pool(c: &mut Config, next: Result<Config>) -> bool {
    let Ok(next) = next else { return false };
    if next.symbols == c.symbols {
        return false;
    }
    c.symbols = next.symbols;
    true
}
pub fn wait(delay: u64, c: &mut Config) {
    let deadline = now().timestamp().saturating_add(delay as i64);
    loop {
        let remaining = deadline - now().timestamp();
        if update_pool(c, config()) || remaining <= 0 {
            break;
        }
        pause(1);
    }
}

#[test]
fn only_valid_watchlists_wake_collection() {
    let make = || toml::from_str::<Config>(include_str!("../fins.example.toml")).unwrap();
    let mut c = make();
    assert!(!update_pool(&mut c, Ok(make())));
    assert!(!update_pool(&mut c, Err("invalid".into())));
    let mut next = make();
    next.auto_review = !c.auto_review;
    next.symbols.reverse();
    assert!(update_pool(&mut c, Ok(next)));
    assert_eq!(c.auto_review, make().auto_review);
    assert_eq!(c.symbols[0], *make().symbols.last().unwrap());
}
#[cfg(test)]
mod tests {
    use super::*;
    fn time(hm: &str) -> Time {
        format!("2026-12-25T{hm}:00+08:00").parse().unwrap()
    }
    #[test]
    fn limits() {
        let t = time("10:00");
        assert!(fresh(t, t + Duration::seconds(4)));
        assert!(!fresh(t, t + Duration::seconds(11)));
        assert!(!fresh(t, time("09:55")));
        assert!(!fresh(time("12:00"), time("12:00")));
    }
    #[test]
    fn retry_is_scoped_to_current_session() {
        let mut retry = Retry::default();
        for _ in 0..6 {
            retry.failed(time("02:00"), 300, false);
        }
        assert_eq!(retry.failed(time("09:02"), 300, false), 300);
        assert_eq!(retry.failed(time("09:07"), 300, false), 600);
        assert_eq!(retry.failed(time("09:28"), 300, false), 120);
        assert_eq!(retry.failed(time("09:30"), 300, false), 300);
        assert_eq!(retry.failed(time("09:35"), 300, false), 600);
        assert_eq!(retry.failed(time("09:45"), 300, false), 900);
        assert_eq!(retry.failed(time("11:30"), 300, false), 60);
        assert_eq!(retry.failed(time("12:59"), 300, false), 60);
        assert_eq!(retry.failed(time("14:59"), 300, false), 60);
        assert_eq!(retry.failed(time("15:00"), 300, false), 300);
        retry.reset();
        assert_eq!(retry.failed(time("15:02"), 300, false), 300);
        assert_eq!(retry.failed(time("09:12"), 300, true), 3600);
        assert_eq!(retry.failed(time("23:59"), 300, true), 60);
        assert_eq!(retry.failed(time("09:02"), 1800, false), 1680);
    }
    #[test]
    fn boundaries() {
        assert_eq!(schedule(time("12:59"), true, true, 300), ("午休", 60));
        assert_eq!(schedule(time("14:59"), true, true, 300), ("下午盘", 60));
        assert_eq!(schedule(time("10:00"), false, true, 300), ("休市", 3600));
        assert_eq!(schedule(time("10:00"), false, false, 300), ("上午盘", 300));
    }

    #[test]
    fn captured_schedule_counts_boundary_once() {
        let captured = time("14:57") + Duration::seconds(30);
        let (_, timing_at_close) = timing(captured, true, true, 300);
        assert_eq!(timing_at_close.delay(17, 0), 150);
        assert_eq!(timing_at_close.delay(17, 39), 111);
        assert_eq!(timing_at_close.delay(17, 163), 10);
        // A normal interval is still measured between cycle starts.
        let (_, regular) = timing(time("14:50"), true, true, 300);
        assert_eq!(regular.delay(17, 39), 244);
        assert_eq!(regular.delay(400, 0), 10);
        for at in ["08:59", "09:29", "11:30", "12:59", "15:29", "23:59"] {
            let (_, event) = timing(time(at), true, true, 300);
            assert_eq!(event.delay(20, 5), 55);
        }
        let (_, midnight) = timing(time("23:59"), false, true, 300);
        assert_eq!(midnight.delay(40, 0), 60);
    }
}
