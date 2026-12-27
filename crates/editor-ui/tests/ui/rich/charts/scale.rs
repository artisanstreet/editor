use super::{Domain, nice_ticks};

#[test]
fn opposite_finite_extremes_keep_ordered_ticks_and_a_usable_midpoint() {
    for max in [1e308, f64::MAX] {
        let domain = Domain::new(-max, max);
        for (value, t) in [(-max, 0.0), (0.0, 0.5), (max, 1.0)] {
            assert!((domain.fraction(value) - t).abs() < f32::EPSILON);
            assert!((domain.value_at(t) - value).abs() < f64::EPSILON);
        }
        for pinned in [false, true] {
            let ticks = nice_ticks(domain, 6, pinned, pinned);
            assert!((3..=8).contains(&ticks.values.len()));
            assert!(
                ticks
                    .values
                    .iter()
                    .all(|v| v.is_finite() && domain.contains(*v))
            );
            assert!(
                ticks
                    .values
                    .windows(2)
                    .all(|pair| domain.fraction(pair[0]) < domain.fraction(pair[1]))
            );
        }
    }
}
