pub(crate) fn declined(engine: &str, reason: Option<&str>) -> String {
    match reason.map(str::trim).filter(|reason| !reason.is_empty()) {
        Some(reason) => format!("{engine} declined this request. {reason}"),
        None => format!("{engine} declined this request."),
    }
}

pub(crate) fn rerouted(from: &str, reason: &str, explanation: Option<&str>) -> String {
    let reason = spaced(reason);
    let handed = match reason.trim() {
        "" => format!("{from} handed this turn off."),
        reason => format!("{from} handed this turn off ({reason})."),
    };
    match explanation.map(str::trim).filter(|text| !text.is_empty()) {
        Some(explanation) => format!("{handed} {explanation}"),
        None => handed,
    }
}

fn spaced(identifier: &str) -> String {
    identifier
        .chars()
        .flat_map(|letter| match letter {
            '_' | '-' => vec![' '],
            upper if upper.is_uppercase() => {
                std::iter::once(' ').chain(upper.to_lowercase()).collect()
            }
            other => vec![other],
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
#[path = "../tests/safety/unit.rs"]
mod tests;
