use artisan_api::NoticeKind;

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

pub(crate) fn rerouted(
    from: &str,
    to: &str,
    reason: &str,
    explanation: Option<&str>,
) -> (NoticeKind, String) {
    let handed = if is_downgrade(from, to) {
        format!("Stopped before {to} could answer instead of {from}.")
    } else {
        format!("{to} answered instead of {from}.")
    };
    let text = match explanation.map(str::trim).filter(|text| !text.is_empty()) {
        Some(explanation) => format!("{handed} {explanation}"),
        None => handed,
    };
    let kind = NoticeKind::Reroute {
        model: to.to_owned(),
        from: Some(from.to_owned()),
        reason: Some(spaced(reason)).filter(|reason| !reason.is_empty()),
    };
    (kind, text)
}

#[derive(Debug, PartialEq, Eq)]
struct Lineage<'a> {
    names: Vec<&'a str>,
    version: Vec<u32>,
}

impl<'a> Lineage<'a> {
    fn of(model: &'a str) -> Self {
        let id = model.split('[').next().unwrap_or(model);
        let mut lineage = Self {
            names: Vec::new(),
            version: Vec::new(),
        };
        for part in id.split(['-', '.', '/']).filter(|part| !part.is_empty()) {
            match part.parse() {
                Ok(number) if part.len() < 4 => lineage.version.push(number),
                Ok(_) => {}
                Err(_) => lineage.names.push(part),
            }
        }
        lineage
    }

    fn claude_tier(&self) -> Option<usize> {
        ["haiku", "sonnet", "opus", "fable"]
            .iter()
            .position(|tier| self.names.contains(tier))
    }
}

#[must_use]
pub fn is_downgrade(from: &str, to: &str) -> bool {
    let (from, to) = (Lineage::of(from), Lineage::of(to));
    let keeps_up = match (from.claude_tier(), to.claude_tier()) {
        (Some(before), Some(after)) if after > before => to.version.first() >= from.version.first(),
        _ => from.names == to.names && to.version >= from.version,
    };
    !keeps_up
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
