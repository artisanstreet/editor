use crate::ui::locale;
use artisan_api::Timestamp;
use chrono::{DateTime, Local};

#[must_use]
pub fn time(at: Timestamp) -> Option<String> {
    let local = DateTime::from_timestamp_millis(at)?
        .with_timezone(&Local)
        .naive_local();
    Some(locale::with_system(|formats| formats.clock(local)))
}

#[must_use]
pub fn date(at: Timestamp) -> Option<String> {
    date_and_clock(at).map(|(date, _)| date)
}

#[must_use]
pub fn date_and_time(at: Timestamp) -> Option<String> {
    let (date, time) = date_and_clock(at)?;
    Some(format!("{date} at {time}"))
}

#[must_use]
pub fn time_and_date(at: Timestamp) -> Option<String> {
    let (date, time) = date_and_clock(at)?;
    Some(format!("{time} on {date}"))
}

fn date_and_clock(at: Timestamp) -> Option<(String, String)> {
    let local = DateTime::from_timestamp_millis(at)?
        .with_timezone(&Local)
        .naive_local();
    Some(locale::with_system(|formats| {
        (formats.date(local.date()), formats.clock(local))
    }))
}
