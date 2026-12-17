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
pub fn date_and_time(at: Timestamp) -> Option<String> {
    let local = DateTime::from_timestamp_millis(at)?
        .with_timezone(&Local)
        .naive_local();
    Some(locale::with_system(|formats| {
        format!("{} at {}", formats.date(local.date()), formats.clock(local))
    }))
}
