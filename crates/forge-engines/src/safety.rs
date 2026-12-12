#[derive(Clone, Copy, Debug)]
pub(crate) enum Policy {
    Cyber,
    Other,
}

impl Policy {
    pub(crate) fn refusal(self, reason: Option<&str>) -> String {
        let summary = match self {
            Self::Cyber => {
                "The model’s safeguards flagged this request because it could help someone carry out a cyberattack."
            }
            Self::Other => "The model’s safeguards flagged this request.",
        };
        match reason.map(str::trim).filter(|reason| !reason.is_empty()) {
            Some(reason) => format!("{summary}\n\n{reason}"),
            None => summary.to_owned(),
        }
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
