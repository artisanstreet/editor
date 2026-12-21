use crate::format;
use crate::server::Tool;
use crate::tools::{CallToolError, args, forge};
use artisan_api::{CatalogSkill, Listing, SkillOrigin, ThreadId};
use forge_runs::{Hub, Refused};
use serde::Deserialize;
use serde_json::{Value, json};

type Result<T, E = CallToolError> = std::result::Result<T, E>;

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "search_marketplace",
            description: "Searches the skills.sh marketplace. Each result has the id install_marketplace_skill takes.",
            properties: || json!({ "query": { "type": "string" } }),
            required: &["query"],
            output_schema: None,
            read_only: true,
            destructive: false,
        },
        Tool {
            name: "install_marketplace_skill",
            description: "Installs a marketplace skill for every harness, by an id from search_marketplace. Asks the user first.",
            properties: || json!({ "id": { "type": "string", "description": "skills.sh:<owner>/<repository>/<skill>" } }),
            required: &["id"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "adopt_skill",
            description: "Takes over a skill that list_skills marks as found in a harness: Artisan keeps it and gives it to every harness. Asks the user first.",
            properties: || json!({ "id": { "type": "string", "description": "A found skill's id from list_skills" } }),
            required: &["id"],
            output_schema: None,
            read_only: false,
            destructive: false,
        },
        Tool {
            name: "discard_skill",
            description: "Deletes a skill that list_skills marks as found in a harness. Asks the user first.",
            properties: || json!({ "id": { "type": "string", "description": "A found skill's id from list_skills" } }),
            required: &["id"],
            output_schema: None,
            read_only: false,
            destructive: true,
        },
    ]
}

pub(crate) async fn call(
    hub: &Hub,
    caller: &ThreadId,
    name: &str,
    arguments: &mut Value,
) -> Result<Option<String>> {
    let text = match name {
        "search_marketplace" => search(hub, arguments.take()).await?,
        "install_marketplace_skill" => install(hub, caller, name, arguments.take()).await?,
        "adopt_skill" => adopt(hub, caller, name, arguments.take()).await?,
        "discard_skill" => discard(hub, caller, name, arguments.take()).await?,
        _ => return Ok(None),
    };
    Ok(Some(text))
}

#[derive(Deserialize)]
struct Chosen {
    id: String,
}

async fn approve(hub: &Hub, caller: &ThreadId, tool: &str, description: String) -> Result<()> {
    hub.ask_approval(caller, tool, description)
        .await
        .map_err(forge("ask the user's approval"))
}

async fn search(hub: &Hub, arguments: Value) -> Result<String> {
    #[derive(Deserialize)]
    struct Search {
        query: String,
    }
    let search: Search = args(arguments)?;
    let query = search.query.trim();
    if query.is_empty() {
        return Err(Refused("Give the words to search for.".to_owned()).into());
    }
    let found = hub
        .extensions()
        .marketplace_search(query)
        .await
        .map_err(forge("search the marketplace"))?;
    Ok(listings(&found))
}

pub(crate) fn listings(found: &[Listing]) -> String {
    let mut named: Vec<(&Listing, usize)> = Vec::new();
    for listing in found {
        match named.iter_mut().find(|(kept, _)| kept.name == listing.name) {
            Some((kept, others)) => {
                *others += 1;
                if listing.installs > kept.installs {
                    *kept = listing;
                }
            }
            None => named.push((listing, 0)),
        }
    }
    if named.is_empty() {
        return "No skills match.".to_owned();
    }
    named
        .into_iter()
        .map(|(listing, others)| {
            let others = match others {
                0 => String::new(),
                1 => ", 1 other publisher".to_owned(),
                others => format!(", {others} other publishers"),
            };
            format!(
                "- **{}** by {}, {}{others} `{}`",
                format::cell(&listing.name),
                format::cell(&listing.publisher),
                match listing.installs {
                    1 => "1 install".to_owned(),
                    installs => format!("{installs} installs"),
                },
                listing.id,
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn catalog(hub: &Hub) -> Result<Vec<CatalogSkill>> {
    hub.extensions()
        .skill_catalog()
        .await
        .map_err(forge("list the skills"))
}

async fn install(hub: &Hub, caller: &ThreadId, tool: &str, arguments: Value) -> Result<String> {
    let chosen: Chosen = args(arguments)?;
    approve(
        hub,
        caller,
        tool,
        format!(
            "Install the marketplace skill {} for every harness",
            chosen.id
        ),
    )
    .await?;
    let before = catalog(hub).await?;
    let after = hub
        .extensions()
        .marketplace_install(&chosen.id)
        .await
        .map_err(forge("install the marketplace skill"))?;
    let added: Vec<String> = after
        .iter()
        .filter(|skill| before.iter().all(|known| known.id != skill.id))
        .map(|skill| format!("**{}** `{}`", skill.name, skill.id))
        .collect();
    Ok(if added.is_empty() {
        format!(
            "Installed {} for every harness. New threads get it.",
            chosen.id
        )
    } else {
        format!(
            "Installed {} for every harness. New threads get it.",
            added.join(", ")
        )
    })
}

async fn found_skill(hub: &Hub, id: &str) -> Result<CatalogSkill> {
    catalog(hub)
        .await?
        .into_iter()
        .find(|skill| skill.id == id && skill.origin == SkillOrigin::Discovered)
        .ok_or_else(|| {
            Refused(format!(
                "No harness has a found skill {id}; list_skills marks the found ones."
            ))
            .into()
        })
}

async fn adopt(hub: &Hub, caller: &ThreadId, tool: &str, arguments: Value) -> Result<String> {
    let chosen: Chosen = args(arguments)?;
    let skill = found_skill(hub, &chosen.id).await?;
    approve(
        hub,
        caller,
        tool,
        format!(
            "Take over the skill {} found in a harness and give it to every harness",
            skill.name
        ),
    )
    .await?;
    let after = hub
        .extensions()
        .adopt_skill(&chosen.id)
        .await
        .map_err(forge("adopt the skill"))?;
    let adopted = after
        .iter()
        .find(|known| known.origin != SkillOrigin::Discovered && known.name == skill.name)
        .map_or_else(String::new, |known| format!(" as `{}`", known.id));
    Ok(format!(
        "Artisan now manages {}{adopted}. New threads get it in every harness.",
        skill.name
    ))
}

async fn discard(hub: &Hub, caller: &ThreadId, tool: &str, arguments: Value) -> Result<String> {
    let chosen: Chosen = args(arguments)?;
    let skill = found_skill(hub, &chosen.id).await?;
    approve(
        hub,
        caller,
        tool,
        format!("Delete the skill {} found in a harness", skill.name),
    )
    .await?;
    hub.extensions()
        .discard_skill(&chosen.id)
        .await
        .map_err(forge("discard the skill"))?;
    Ok(format!("Deleted {}.", skill.name))
}

#[cfg(test)]
#[path = "../tests/skills/unit.rs"]
mod tests;
