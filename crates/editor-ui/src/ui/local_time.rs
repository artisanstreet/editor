use crate::ui::locale::{self, Formats};
use artisan_api::Timestamp;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};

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

pub(crate) fn occasion(at: Timestamp) -> String {
    let Some(local) = DateTime::from_timestamp_millis(at).map(|at| at.with_timezone(&Local)) else {
        return String::new();
    };
    locale::with_system(|formats| {
        occasion_on(formats, local.naive_local(), Local::now().date_naive())
    })
}

pub(crate) fn occasion_on(formats: &Formats, at: NaiveDateTime, today: NaiveDate) -> String {
    match (at.date() - today).num_days() {
        0 => {
            let clock = formats.clock(at);
            for period in ["AM", "PM"] {
                if let Some(time) = clock.strip_suffix(period) {
                    let time = time.trim_end();
                    return format!(
                        "at {}{}",
                        time.strip_suffix(":00").unwrap_or(time),
                        period.to_ascii_lowercase()
                    );
                }
            }
            format!("at {clock}")
        }
        1 => "tomorrow".to_owned(),
        2..=6 => format!("on {}", at.format("%A")),
        _ => format!("on {}", formats.date(at.date())),
    }
}

#[cfg(test)]
#[path = "../../tests/ui/local_time.rs"]
mod tests;
