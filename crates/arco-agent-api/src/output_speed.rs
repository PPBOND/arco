use arco_proto::{OutputSpeed, OutputSpeedBasis};
use std::time::Instant;

pub fn sample_delta(
    start_tokens: u64,
    end_tokens: u64,
    started_at: Instant,
    ended_at: Instant,
    basis: OutputSpeedBasis,
) -> Option<OutputSpeed> {
    let tokens = end_tokens.checked_sub(start_tokens).filter(|n| *n > 0)?;
    let elapsed = ended_at.checked_duration_since(started_at)?;
    let micros = u64::try_from(elapsed.as_micros()).ok().filter(|n| *n > 0)?;
    Some(OutputSpeed {
        tokens,
        ms: u64::try_from(elapsed.as_millis().max(1)).ok()?,
        approximate: true,
        basis: Some(basis),
        elapsed_micros: Some(micros),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn native_counter_differences_exclude_the_whole_initial_chunk() {
        let first = Instant::now();
        let sample = sample_delta(
            17,
            117,
            first,
            first + Duration::from_secs(2),
            OutputSpeedBasis::CounterWindow,
        )
        .unwrap();
        assert_eq!(
            (sample.tokens, sample.ms, sample.elapsed_micros),
            (100, 2000, Some(2_000_000))
        );
        assert!(sample.approximate);
        assert_eq!(sample.basis, Some(OutputSpeedBasis::CounterWindow));
    }

    #[test]
    fn rejects_missing_intervals_regressing_counters_and_reversed_clocks() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        for (start, end, a, b) in [
            (7, 7, now, later),
            (8, 7, now, later),
            (0, 50, now, now),
            (0, 50, later, now),
        ] {
            assert!(sample_delta(start, end, a, b, OutputSpeedBasis::CounterWindow).is_none());
        }
    }

    #[test]
    fn short_samples_keep_timer_precision_without_arbitrary_token_cutoffs() {
        let now = Instant::now();
        let sample = sample_delta(
            1,
            3,
            now,
            now + Duration::from_micros(1250),
            OutputSpeedBasis::CounterWindow,
        )
        .unwrap();
        assert_eq!(sample.elapsed_micros, Some(1250));
        assert_eq!(
            sample.tokens as f64 * 1_000_000. / sample.elapsed_micros.unwrap() as f64,
            1600.
        );
        assert_eq!(sample.ms, 1);
    }

    #[test]
    fn old_wire_samples_still_work_and_new_clients_prefer_microseconds() {
        let mut sample: OutputSpeed =
            serde_json::from_str(r#"{"tokens":100,"ms":2000,"approximate":true}"#).unwrap();
        assert_eq!(sample.per_second(), Some(50.));
        assert_eq!(sample.basis, None);
        sample.ms = 1000;
        sample.elapsed_micros = Some(2_000_000);
        assert_eq!(sample.per_second(), Some(50.));
        sample.elapsed_micros = Some(0);
        assert_eq!(sample.per_second(), None);
    }
    #[test]
    fn turn_average_uses_the_whole_matching_turn_interval() {
        let now = Instant::now();
        let sample = sample_delta(
            1000,
            1200,
            now,
            now + Duration::from_secs(10),
            OutputSpeedBasis::TurnAverage,
        )
        .unwrap();
        assert_eq!(
            (sample.tokens, sample.elapsed_micros),
            (200, Some(10_000_000))
        );
        assert_eq!(sample.basis, Some(OutputSpeedBasis::TurnAverage));
    }
}
