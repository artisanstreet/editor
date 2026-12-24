use super::{
    permissions::{Grant, Grants},
    screens::Screen,
};
use artisan_api::desktop::shared::{Control, Obstacle, Permission, Prompt, Scene, Stage};
use desktop_service::ipc::SessionScene;
use objc2_core_foundation::{CFDictionary, CFString, CFType};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowOwnerName,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Circumstances<'a> {
    pub(super) session: &'a SessionScene,
    pub(super) prompt: Option<Prompt>,
    pub(super) grants: Grants,
    pub(super) screens: &'a [Screen],
    pub(super) input_ignored: bool,
}

pub(super) fn stage(now: Circumstances<'_>) -> Stage {
    let scene = match (now.session, now.prompt) {
        (SessionScene::SignIn, _) => Scene::SignIn,
        (SessionScene::Locked { .. }, _) => Scene::Locked,
        (SessionScene::Active { .. }, Some(prompt)) => Scene::Protected(prompt),
        (SessionScene::Active { .. }, None) => Scene::Desktop,
    };
    let hidden = |obstacle| Stage::Hidden { scene, obstacle };
    if now.screens.is_empty() {
        return Stage::NoDisplay;
    }
    if now.grants.screen_recording == Grant::Missing {
        return hidden(Obstacle::Permission(Permission::ScreenRecording));
    }
    if now.screens.iter().all(|screen| screen.asleep) {
        return hidden(Obstacle::DisplayAsleep);
    }
    Stage::Showing {
        scene,
        control: if now.grants.control == Grant::Missing {
            Control::Blocked(Obstacle::Permission(Permission::InputControl))
        } else if now.input_ignored {
            Control::Blocked(Obstacle::SystemForbids)
        } else {
            Control::Possible
        },
    }
}

pub(super) fn prompt_of(owner: &str) -> Option<Prompt> {
    match owner {
        "SecurityAgent" | "coreautha" | "LocalAuthenticationRemoteService" => {
            Some(Prompt::Administrator)
        }
        "UserNotificationCenter" | "universalAccessAuthWarn" => Some(Prompt::Privacy),
        _ => None,
    }
}

pub(super) fn prompt() -> Option<Prompt> {
    let windows = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    let windows = unsafe { windows.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    windows
        .iter()
        .filter_map(|window| {
            let owner = window.get(unsafe { kCGWindowOwnerName })?;
            let owner = owner.downcast::<CFString>().ok()?;
            prompt_of(&owner.to_string())
        })
        .min_by_key(|prompt| match prompt {
            Prompt::Administrator => 0,
            Prompt::Credentials => 1,
            Prompt::Privacy => 2,
        })
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/scene.rs"]
mod tests;
