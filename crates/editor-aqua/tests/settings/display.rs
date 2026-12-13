use editor_aqua::settings::display::DisplayRate;
use std::time::Duration;

#[test]
fn refresh_choices_omit_rates_that_round_to_the_limit() {
    let rates = [
        Some(Duration::from_nanos(6_944_444)),
        Some(Duration::from_nanos(16_666_667)),
        Some(Duration::from_nanos(16_683_350)),
        Some(Duration::ZERO),
        None,
    ]
    .map(DisplayRate::of);
    assert_eq!(
        rates.map(DisplayRate::choices),
        [
            Some(["60 Hz".into(), "144 Hz".into()]),
            None,
            None,
            Some(["60 Hz".into(), "Native".into()]),
            Some(["60 Hz".into(), "Native".into()]),
        ]
    );
}
