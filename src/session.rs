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
    (label, interval.max(base).min(remaining.max(10)))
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
    fn boundaries() {
        assert_eq!(schedule(time("12:59"), true, true, 300), ("午休", 60));
        assert_eq!(schedule(time("14:59"), true, true, 300), ("下午盘", 60));
        assert_eq!(schedule(time("10:00"), false, true, 300), ("休市", 3600));
        assert_eq!(schedule(time("10:00"), false, false, 300), ("上午盘", 300));
    }
}
