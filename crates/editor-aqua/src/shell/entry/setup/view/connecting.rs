use super::{
    Action, AlignItems, ArtisanTheme, Container, Core, Element, Entry, Space, Style, TextRole, ui,
};
use crate::shell::entry::setup::connecting::Standing;

struct Ask {
    title: &'static str,
    detail: &'static str,
    label: &'static str,
}

impl Entry {
    pub(super) fn connecting(&self, core: &Core, theme: &ArtisanTheme) -> Element {
        let standing = self.standing(core);
        let ask = match standing {
            Standing::Quiet => return Container::new().build(),
            Standing::Waiting => {
                return super::centered(ui::text(
                    theme,
                    TextRole::Label,
                    ui::Ink::Muted,
                    "Getting things ready…",
                ));
            }
            Standing::Problem(problem) => {
                return ui::stack(Space::S24)
                    .child(ui::problem(theme, "setup-connect-error", problem).build())
                    .child(super::centered(self.primary(
                        theme,
                        "Try again",
                        Action::Pair,
                    )))
                    .build();
            }
            Standing::Stuck => Ask {
                title: "This is taking longer than usual",
                detail: "Artisan is still waiting for Forge on this computer.",
                label: "Try again",
            },
            Standing::Unconfirmed => Ask {
                title: "Add this computer?",
                detail: "A request to add it to your Artisan account is waiting.",
                label: "Add computer",
            },
            Standing::Removed => Ask {
                title: "Add this computer back?",
                detail: "It was removed from your Artisan account.",
                label: "Add it back",
            },
            Standing::Elsewhere => Ask {
                title: "This computer is already being added",
                detail: "Finish the request that is open on this computer, then try again.",
                label: "Try again",
            },
            Standing::Claimed => Ask {
                title: "This computer belongs to another account",
                detail: "Sign in with the Artisan account that uses it.",
                label: "Switch account",
            },
        };
        ui::stack(Space::S24)
            .style(Style::new().align(AlignItems::CENTER))
            .child(
                ui::stack(Space::S6)
                    .style(Style::new().align(AlignItems::CENTER))
                    .child(
                        TextRole::Heading
                            .text(theme, ask.title)
                            .wrap(true)
                            .build()
                            .role(aqua_core::Role::Heading(1)),
                    )
                    .child(ui::text(theme, TextRole::Label, ui::Ink::Muted, ask.detail))
                    .build(),
            )
            .child(self.primary(theme, ask.label, Action::Pair))
            .build()
    }
}
