pub const AGENT_NAMES: [&str; 101] = [
    "Apricot", "Beaker", "Bev", "Biff", "Bimp", "Blip", "Bramble", "Brisket", "Bunt", "Caper",
    "Clank", "Cobble", "Crumpet", "Dink", "Doink", "Dorf", "Drib", "Ebb", "Fennel", "Fidget",
    "Fip", "Fizz", "Flump", "Frizz", "Gherkin", "Gimbal", "Gizmo", "Gnarl", "Gorp", "Gumbo",
    "Hiccup", "Hoot", "Jib", "Jumble", "Kerf", "Kip", "Kipper", "Klob", "Knack", "Limpet", "Lint",
    "Marmot", "Merv", "Midge", "Mlem", "Mump", "Newt", "Nib", "Nook", "Nub", "Ocelot", "Ogg",
    "Okra", "Orv", "Parsnip", "Peb", "Peep", "Pickle", "Pigeon", "Pip", "Plink", "Plinth", "Plop",
    "Pogo", "Pud", "Quark", "Quib", "Quince", "Quip", "Quokka", "Radish", "Ratchet", "Rhubarb",
    "Rivet", "Scone", "Skiff", "Smudge", "Snib", "Snorkel", "Spigot", "Sprocket", "Spud", "Squib",
    "Squid", "Stoat", "Tibb", "Tink", "Tock", "Turnip", "Twig", "Urchin", "Vole", "Widget", "Wob",
    "Wombat", "Wonk", "Yip", "Yodel", "Zither", "Zonk", "Zot",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldAgentNames(std::collections::HashSet<String>);

impl HeldAgentNames {
    #[must_use]
    pub fn new<'a>(held: impl IntoIterator<Item = &'a str>) -> Self {
        Self(held.into_iter().map(str::to_lowercase).collect())
    }

    #[must_use]
    fn holds(&self, name: &str) -> bool {
        self.0.contains(&name.to_lowercase())
    }

    #[must_use]
    pub fn keep_or_choose(&self, kept: Option<String>, seed: &str) -> String {
        match kept {
            Some(kept) if !self.holds(&kept) => kept,
            Some(_) | None => self.choose(seed),
        }
    }

    #[must_use]
    fn choose(&self, seed: &str) -> String {
        let pick = seed_hash(seed);
        let mut generation = 1u32;
        loop {
            let free: Vec<String> = AGENT_NAMES
                .iter()
                .map(|name| {
                    if generation == 1 {
                        (*name).to_owned()
                    } else {
                        format!("{name} {generation}")
                    }
                })
                .filter(|name| !self.holds(name))
                .collect();
            if let Some(name) = pick_from(&free, pick) {
                return name.clone();
            }
            generation += 1;
        }
    }
}

#[must_use]
pub fn fallback_agent_name(seed: &str) -> &'static str {
    pick_from(&AGENT_NAMES, seed_hash(seed))
        .copied()
        .unwrap_or("Agent")
}

fn pick_from<T>(from: &[T], pick: u64) -> Option<&T> {
    let len = u64::try_from(from.len()).ok().filter(|len| *len > 0)?;
    from.get(usize::try_from(pick % len).ok()?)
}

fn seed_hash(seed: &str) -> u64 {
    seed.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
#[path = "../tests/agent_names/unit.rs"]
mod tests;
