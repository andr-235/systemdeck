use serde_json::Value;

pub const MIN_INTERVAL_MS: u64 = 500;
pub const MAX_INTERVAL_MS: u64 = 5000;
pub const DEFAULT_INTERVAL_MS: u64 = 1000;
pub const INVALID_SUBSCRIBE_MESSAGE: &str = "Invalid liveSubscribe payload";

pub fn clamp_interval_ms(value: f64) -> u64 {
    if !value.is_finite() {
        return DEFAULT_INTERVAL_MS;
    }
    value
        .round()
        .clamp(MIN_INTERVAL_MS as f64, MAX_INTERVAL_MS as f64) as u64
}

pub fn parse_subscribe_interval_ms(request: Option<&Value>) -> Result<u64, &'static str> {
    let Some(value) = request else {
        return Ok(DEFAULT_INTERVAL_MS);
    };
    if value.is_null() {
        return Ok(DEFAULT_INTERVAL_MS);
    }
    let Some(object) = value.as_object() else {
        return Err(INVALID_SUBSCRIBE_MESSAGE);
    };
    match object.get("intervalMs") {
        None => Ok(DEFAULT_INTERVAL_MS),
        Some(Value::Number(number)) => {
            let value = number.as_f64().ok_or(INVALID_SUBSCRIBE_MESSAGE)?;
            if !value.is_finite() {
                return Err(INVALID_SUBSCRIBE_MESSAGE);
            }
            Ok(clamp_interval_ms(value))
        }
        Some(_) => Err(INVALID_SUBSCRIBE_MESSAGE),
    }
}

pub fn should_emit(visible: bool, subscribed: bool) -> bool {
    visible && subscribed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickPlan {
    Stop,
    Wait(u64),
    Emit { generation: u64 },
}

/// Pure schedule state: interval clamp, generation-based cancellation and
/// hidden-window pause. Time is passed in by the caller so tests use a fake clock.
#[derive(Debug)]
pub struct LiveScheduler {
    interval_ms: u64,
    subscribed: bool,
    generation: u64,
    in_flight: bool,
    next_due_ms: Option<u64>,
}

impl LiveScheduler {
    pub fn new() -> Self {
        Self {
            interval_ms: DEFAULT_INTERVAL_MS,
            subscribed: false,
            generation: 0,
            in_flight: false,
            next_due_ms: None,
        }
    }

    pub fn interval_ms(&self) -> u64 {
        self.interval_ms
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_subscribed(&self) -> bool {
        self.subscribed
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    pub fn subscribe(&mut self, interval_ms: u64) -> u64 {
        let clamped = interval_ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS);
        self.interval_ms = clamped;
        self.subscribed = true;
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
        self.next_due_ms = None;
        clamped
    }

    pub fn unsubscribe(&mut self) {
        self.subscribed = false;
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = false;
        self.next_due_ms = None;
    }

    pub fn should_emit(&self, visible: bool) -> bool {
        should_emit(visible, self.subscribed) && !self.in_flight
    }

    pub fn plan_tick_for(&mut self, generation: u64, now_ms: u64, visible: bool) -> TickPlan {
        if !self.subscribed || generation != self.generation {
            return TickPlan::Stop;
        }
        if self.in_flight {
            return TickPlan::Wait(self.remaining_ms(now_ms).max(1));
        }
        if !should_emit(visible, self.subscribed) {
            self.next_due_ms = Some(now_ms.saturating_add(self.interval_ms));
            return TickPlan::Wait(self.interval_ms);
        }
        match self.next_due_ms {
            Some(due) if now_ms < due => TickPlan::Wait(due - now_ms),
            _ => {
                self.in_flight = true;
                self.next_due_ms = Some(now_ms.saturating_add(self.interval_ms));
                TickPlan::Emit {
                    generation: self.generation,
                }
            }
        }
    }

    /// Clears the in-flight guard only if `generation` is still current; an old
    /// loop must not emit after resubscribe/unsubscribe.
    pub fn finish_tick_for(&mut self, generation: u64) -> bool {
        if generation != self.generation || !self.subscribed {
            return false;
        }
        self.in_flight = false;
        true
    }

    fn remaining_ms(&self, now_ms: u64) -> u64 {
        self.next_due_ms
            .map_or(self.interval_ms, |due| due.saturating_sub(now_ms))
    }
}

impl Default for LiveScheduler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clamps_and_rounds_interval_like_electron() {
        assert_eq!(clamp_interval_ms(100.0), MIN_INTERVAL_MS);
        assert_eq!(clamp_interval_ms(10_000.0), MAX_INTERVAL_MS);
        assert_eq!(clamp_interval_ms(1234.4), 1234);
        assert_eq!(clamp_interval_ms(1234.5), 1235);
        assert_eq!(clamp_interval_ms(f64::NAN), DEFAULT_INTERVAL_MS);
        assert_eq!(clamp_interval_ms(f64::INFINITY), DEFAULT_INTERVAL_MS);
        assert_eq!(clamp_interval_ms(f64::NEG_INFINITY), DEFAULT_INTERVAL_MS);
    }

    #[test]
    fn parses_subscribe_request_and_rejects_wrong_types() {
        assert_eq!(parse_subscribe_interval_ms(None), Ok(1000));
        assert_eq!(parse_subscribe_interval_ms(Some(&Value::Null)), Ok(1000));
        assert_eq!(parse_subscribe_interval_ms(Some(&json!({}))), Ok(1000));
        assert_eq!(
            parse_subscribe_interval_ms(Some(&json!({ "intervalMs": 100 }))),
            Ok(500)
        );
        assert_eq!(
            parse_subscribe_interval_ms(Some(&json!({ "intervalMs": 10000 }))),
            Ok(5000)
        );
        assert_eq!(
            parse_subscribe_interval_ms(Some(&json!({ "intervalMs": 1234.6 }))),
            Ok(1235)
        );
        assert!(parse_subscribe_interval_ms(Some(&json!({ "intervalMs": "500" }))).is_err());
        assert!(parse_subscribe_interval_ms(Some(&json!({ "intervalMs": null }))).is_err());
        assert!(parse_subscribe_interval_ms(Some(&json!("bad"))).is_err());
        assert!(parse_subscribe_interval_ms(Some(&json!([500]))).is_err());
    }

    #[test]
    fn visibility_and_subscription_decide_emission() {
        assert!(should_emit(true, true));
        assert!(!should_emit(false, true));
        assert!(!should_emit(true, false));
        assert!(!should_emit(false, false));
    }

    #[test]
    fn scheduler_uses_fake_clock_cadence_and_in_flight_guard() {
        let mut scheduler = LiveScheduler::new();
        assert_eq!(scheduler.interval_ms(), DEFAULT_INTERVAL_MS);
        assert_eq!(scheduler.plan_tick_for(0, 0, true), TickPlan::Stop);

        assert_eq!(scheduler.subscribe(100), MIN_INTERVAL_MS);
        let generation = scheduler.generation();
        let mut now = 10_000;

        assert_eq!(
            scheduler.plan_tick_for(generation, now, true),
            TickPlan::Emit { generation }
        );
        assert!(scheduler.is_in_flight());
        assert!(!scheduler.should_emit(true));
        assert_eq!(
            scheduler.plan_tick_for(generation, now + 100, true),
            TickPlan::Wait(400)
        );
        assert!(scheduler.finish_tick_for(generation));
        assert_eq!(
            scheduler.plan_tick_for(generation, now, true),
            TickPlan::Wait(500)
        );

        now += 500;
        assert_eq!(
            scheduler.plan_tick_for(generation, now, true),
            TickPlan::Emit { generation }
        );
        assert!(scheduler.finish_tick_for(generation));

        assert_eq!(scheduler.subscribe(10_000), MAX_INTERVAL_MS);
        assert_ne!(scheduler.generation(), generation);
        assert_eq!(
            scheduler.plan_tick_for(generation, now, true),
            TickPlan::Stop
        );
        let replaced = scheduler.generation();
        assert_eq!(
            scheduler.plan_tick_for(replaced, now, true),
            TickPlan::Emit {
                generation: replaced
            }
        );
        assert!(scheduler.finish_tick_for(replaced));

        scheduler.unsubscribe();
        assert!(!scheduler.is_subscribed());
        assert_eq!(scheduler.plan_tick_for(replaced, now, true), TickPlan::Stop);
        assert!(!scheduler.finish_tick_for(replaced));
    }

    #[test]
    fn hidden_window_pauses_emission_but_keeps_cadence() {
        let mut scheduler = LiveScheduler::new();
        assert_eq!(scheduler.subscribe(500), 500);
        let generation = scheduler.generation();

        assert_eq!(
            scheduler.plan_tick_for(generation, 1_000, false),
            TickPlan::Wait(500)
        );
        assert!(!scheduler.is_in_flight());
        assert_eq!(
            scheduler.plan_tick_for(generation, 1_500, false),
            TickPlan::Wait(500)
        );
        assert!(!scheduler.is_in_flight());
        assert_eq!(
            scheduler.plan_tick_for(generation, 2_000, true),
            TickPlan::Emit { generation }
        );
    }
}
