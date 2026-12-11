use artisan_api::{Plan, PlanReading};

pub(crate) fn chatgpt(kind: &str) -> PlanReading {
    match kind {
        "free" => known(Plan::ChatgptFree),
        "go" => known(Plan::ChatgptGo),
        "plus" => known(Plan::ChatgptPlus),
        "prolite" => known(Plan::ChatgptPro100),
        "pro" => known(Plan::ChatgptPro200),
        "promax" => known(Plan::ChatgptPro500),
        "self_serve_business_prolite" => known(Plan::ChatgptBusinessPremium),
        "team" | "business" | "self_serve_business_usage_based" => known(Plan::ChatgptBusiness),
        "enterprise" | "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" => {
            known(Plan::ChatgptEnterprise)
        }
        "edu" | "edu_plus" | "edu_pro" => known(Plan::ChatgptEdu),
        _ => unrecognised(kind),
    }
}

pub(crate) fn claude(subscription: &str, tier: Option<&str>) -> PlanReading {
    let multiplier = tier.and_then(|tier| {
        [("20x", Plan::ClaudeUltra), ("5x", Plan::ClaudeMax)]
            .into_iter()
            .find_map(|(marker, plan)| tier.contains(marker).then_some(plan))
    });
    match (subscription.to_ascii_lowercase().as_str(), multiplier) {
        ("max", Some(plan)) => known(plan),
        ("ultra", _) => known(Plan::ClaudeUltra),
        ("pro", _) => known(Plan::ClaudePro),
        ("team", _) => known(Plan::ClaudeTeam),
        ("enterprise", _) => known(Plan::ClaudeEnterprise),
        ("free", _) => known(Plan::ClaudeFree),
        (_, _) => unrecognised(&format!("{subscription}/{}", tier.unwrap_or("no tier"))),
    }
}

pub(crate) fn google(tier: &str) -> PlanReading {
    match tier {
        "g1-ultra-tier" => known(Plan::GoogleUltra),
        "g1-pro-tier" => known(Plan::GooglePro),
        "free-tier" => known(Plan::GoogleFree),
        _ => unrecognised(tier),
    }
}

const fn known(plan: Plan) -> PlanReading {
    PlanReading::Known { plan }
}

fn unrecognised(raw: &str) -> PlanReading {
    PlanReading::Unrecognised {
        raw: raw.to_owned(),
    }
}

#[cfg(test)]
#[path = "../tests/plan/unit.rs"]
mod tests;
