#[cfg(not(target_arch = "wasm32"))]
use aqua_protocol::{DialogKind, DialogSpec};
use aqua_protocol::{DialogOutcome, RequestId};
use std::cell::RefCell;
use std::collections::HashMap;

type Route = Box<dyn FnOnce(DialogOutcome)>;

#[derive(Default)]
pub struct DialogRoutes {
    routes: RefCell<HashMap<RequestId, Route>>,
}

impl std::fmt::Debug for DialogRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialogRoutes").finish_non_exhaustive()
    }
}

impl DialogRoutes {
    pub fn route(&self, request: RequestId, route: impl FnOnce(DialogOutcome) + 'static) {
        self.routes.borrow_mut().insert(request, Box::new(route));
    }

    pub fn complete(&self, request: RequestId, outcome: DialogOutcome) -> bool {
        let route = self.routes.borrow_mut().remove(&request);
        match route {
            Some(route) => {
                route(outcome);
                true
            }
            None => false,
        }
    }

    pub fn clear(&self) {
        self.routes.borrow_mut().clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_file(
    ctx: &mut aqua::AppCtx<'_>,
    window: aqua::prelude::AquaWindowId,
    routes: &DialogRoutes,
    file_name: &str,
    route: impl FnOnce(DialogOutcome) + 'static,
) {
    let request = ctx.dialog(
        window,
        DialogSpec {
            kind: DialogKind::SaveFile {
                suggested_name: file_name.to_owned(),
            },
            title: String::new(),
            filters: Vec::new(),
        },
    );
    routes.route(request, route);
}

#[cfg(target_arch = "wasm32")]
pub fn save_file(
    _ctx: &mut aqua::AppCtx<'_>,
    _window: aqua::prelude::AquaWindowId,
    _routes: &DialogRoutes,
    file_name: &str,
    route: impl FnOnce(DialogOutcome) + 'static,
) {
    route(DialogOutcome::Chosen(vec![file_name.to_owned()]));
}

#[cfg(not(target_arch = "wasm32"))]
pub fn attach_files_spec() -> DialogSpec {
    DialogSpec {
        kind: DialogKind::OpenFile { multiple: true },
        title: "Attach files".to_owned(),
        filters: Vec::new(),
    }
}

#[cfg(target_os = "ios")]
pub fn choose_picture_spec() -> DialogSpec {
    DialogSpec {
        kind: DialogKind::OpenFile { multiple: false },
        title: "Choose a profile picture".to_owned(),
        filters: vec![aqua_protocol::DialogFilter {
            label: "Images".to_owned(),
            extensions: ["png", "jpg", "jpeg", "webp"].map(str::to_owned).to_vec(),
        }],
    }
}

pub fn chosen_path(outcome: DialogOutcome) -> Result<Option<std::path::PathBuf>, String> {
    match outcome {
        DialogOutcome::Chosen(paths) => Ok(paths.into_iter().next().map(Into::into)),
        DialogOutcome::Dismissed => Ok(None),
        DialogOutcome::Failed(message) => Err(message),
    }
}
