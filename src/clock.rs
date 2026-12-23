use time::{Duration, OffsetDateTime, UtcOffset};

use crate::history::Session;

pub const PRESETS: [u8; 4] = [10, 15, 20, 25];

#[derive(Clone, Copy)]
enum Phase {
    Ready,
    Running {
        start: OffsetDateTime,
        deadline: u64,
    },
    Complete,
}

pub struct Clock {
    minutes: u8,
    phase: Phase,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            minutes: PRESETS[3],
            phase: Phase::Ready,
        }
    }
}

impl Clock {
    pub fn minutes(&self) -> u8 {
        self.minutes
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub fn complete(&self) -> bool {
        matches!(self.phase, Phase::Complete)
    }

    pub fn select(&mut self, minutes: u8) {
        if !self.running() && PRESETS.contains(&minutes) {
            self.minutes = minutes;
            self.phase = Phase::Ready;
        }
    }

    pub fn start(&mut self, start: OffsetDateTime, now_ms: u64) {
        if !self.running() {
            self.phase = Phase::Running {
                start,
                deadline: now_ms + u64::from(self.minutes) * 60_000,
            };
        }
    }

    pub fn cancel(&mut self) {
        self.phase = Phase::Ready;
    }

    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        match self.phase {
            Phase::Ready => u64::from(self.minutes) * 60_000,
            Phase::Running { deadline, .. } => deadline.saturating_sub(now_ms),
            Phase::Complete => 0,
        }
    }

    pub fn finish_if_due(&mut self, now_ms: u64) -> Option<Session> {
        let Phase::Running { start, deadline } = self.phase else {
            return None;
        };
        if now_ms < deadline {
            return None;
        }
        self.phase = Phase::Complete;
        // A delayed window message (for example after sleep) must not move the finish date.
        let end = start + Duration::minutes(self.minutes.into());
        let offset = UtcOffset::local_offset_at(end).unwrap_or(start.offset());
        Some(Session {
            start,
            end: end.to_offset(offset),
            minutes: self.minutes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_wakeup_finishes_the_selected_session_exactly_once() {
        let mut clock = Clock::default();
        let start = OffsetDateTime::UNIX_EPOCH;
        for minutes in PRESETS {
            clock.select(minutes);
            clock.start(start, 700);
            clock.select(10);
            let deadline = 700 + u64::from(minutes) * 60_000;
            assert_eq!(clock.remaining_ms(deadline - 1), 1);
            assert!(clock.finish_if_due(deadline - 1).is_none());
            let session = clock.finish_if_due(deadline + 90_000).unwrap();
            assert_eq!(session.end - start, Duration::minutes(minutes.into()));
            assert!(clock.finish_if_due(deadline + 91_000).is_none());
        }
    }

    #[test]
    fn cancellation_does_not_count_or_expire_a_restarted_timer() {
        let mut clock = Clock::default();
        clock.select(10);
        clock.start(OffsetDateTime::UNIX_EPOCH, 0);
        clock.cancel();
        assert!(clock.finish_if_due(600_000).is_none());
        clock.start(OffsetDateTime::UNIX_EPOCH, 700_000);
        assert!(clock.finish_if_due(700_001).is_none());
        assert!(clock.finish_if_due(1_300_000).is_some());
    }
}
