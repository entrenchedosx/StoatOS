use stoat_util::datetime::DateTime;
pub fn uptime_ms() -> u64 {
    stoat_rt::time_ms() as u64
}
/// CPU microseconds consumed by this process (user plus system).
pub fn cpu_us() -> u64 {
    stoat_rt::cpu_time_us()
}
fn timer() -> (u64, u64) {
    parse_timer(&crate::sysinfo::read("/sys/uptime")).unwrap_or((0, 0))
}
fn parse_timer(text: &str) -> Option<(u64, u64)> {
    let text = text.lines().find_map(|line| line.strip_prefix("timer ticks: "))?;
    let (ticks, rest) = text.split_once(" at ")?;
    Some((ticks.parse().ok()?, rest.strip_suffix(" Hz")?.parse().ok()?))
}
pub fn ticks() -> u64 {
    timer().0
}
pub fn tick_hz() -> u64 {
    timer().1
}
pub fn wall_clock() -> Option<DateTime> {
    let text = crate::sysinfo::read("/sys/clock");
    Some(DateTime::from_unix(text.trim().parse().ok()?))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timer_report_is_parsed_without_fabricating_frequency() {
        assert_eq!(parse_timer("12 seconds (12s)\ntimer ticks: 12304 at 1000 Hz\n"), Some((12304, 1000)));
        assert_eq!(parse_timer("clock unavailable"), None);
    }
}
