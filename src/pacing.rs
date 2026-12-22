//! Pace animation redraws only. Real input never waits behind the frame budget.
use std::time::{Duration, Instant};

pub(super) const DEFAULT_HZ: u16 = 480;
pub(super) const RATES: &[u16] = &[60, 90, 120, 144, 165, 180, 240, 360, 480, 540, 0];
pub(super) fn label(hz: u16) -> String {
    if hz == 0 {
        "Uncapped".into()
    } else {
        format!("{hz} FPS")
    }
}

#[derive(Default)]
pub(super) struct FrameClock {
    deadline: Option<Instant>,
    rate: u16,
    last: Option<Instant>,
    window: Option<Instant>,
    intervals: u32,
    pub(super) recent: Option<u32>,
}

impl FrameClock {
    fn schedule(&mut self, now: Instant, hz: u16, has_input: bool) -> Duration {
        if hz == 0 {
            self.deadline = None;
            self.rate = 0;
            return Duration::ZERO;
        }
        let period = Duration::from_secs_f64(1.0 / f64::from(hz));
        let target = self
            .deadline
            .filter(|t| !has_input && hz == self.rate && now.saturating_duration_since(*t) < period)
            .unwrap_or(now);
        // Keep a fixed timeline so scheduler jitter does not accumulate. Drop missed
        // deadlines after a stall instead of issuing a burst of catch-up renders.
        self.rate = hz;
        self.deadline = Some(target + period);
        target.saturating_duration_since(now)
    }

    pub(super) fn pace(&mut self, hz: u16, has_input: bool, meter: bool, time: &mut Option<f64>) {
        let start = Instant::now();
        let wait = self.schedule(start, hz, has_input);
        if !wait.is_zero() {
            std::thread::sleep(wait);
            // eframe timestamps input before calling this hook. Adjust the frame
            // timestamp as well, or fast frames show uneven caret motion.
            if let Some(t) = time {
                *t += start.elapsed().as_secs_f64();
            }
        }
        if meter {
            self.sample(Instant::now());
        } else if self.last.is_some() {
            self.last = None;
            self.recent = None;
        }
    }

    // Sample existing redraws without requesting any extra work while idle.
    fn sample(&mut self, now: Instant) {
        let previous = self.last.replace(now);
        if previous.is_none_or(|t| now.duration_since(t) > Duration::from_millis(80)) {
            self.intervals = 0;
            self.window = Some(now);
            self.recent = None;
            return;
        }
        self.intervals += 1;
        let span = now.duration_since(*self.window.get_or_insert(now));
        if span >= Duration::from_millis(75) {
            self.recent = Some((f64::from(self.intervals) / span.as_secs_f64()).round() as u32);
            self.intervals = 0;
            self.window = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_input_idle_and_rate_changes_never_queue_behind_animation() {
        let mut clock = FrameClock::default();
        let at = Instant::now();
        let tick = Duration::from_secs_f64(1. / 480.);
        assert!(clock.schedule(at, 480, false).is_zero());
        assert_eq!(clock.schedule(at + tick / 2, 480, false), tick - tick / 2);
        assert!(clock.schedule(at + tick, 480, true).is_zero());
        assert!(clock.schedule(at + tick, 60, false).is_zero());
        assert!(clock.schedule(at + tick, 0, false).is_zero());
        assert!(clock.schedule(at + tick, 0, false).is_zero());
        assert!(clock.schedule(at + tick, 480, false).is_zero());
        assert!(clock.schedule(at + 200 * tick, 480, false).is_zero());
        assert_eq!(clock.schedule(at + 200 * tick, 480, false), tick);
    }
    #[test]
    fn idle_gap_resets_live_rate() {
        let mut clock = FrameClock::default();
        let at = Instant::now();
        for n in 0..=48 {
            clock.sample(at + Duration::from_secs_f64(n as f64 / 480.));
        }
        assert_eq!(clock.recent, Some(480));
        clock.sample(at + Duration::from_secs(2));
        assert_eq!(clock.recent, None);
    }
}
