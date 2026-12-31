pub(crate) mod cursor;
pub(crate) mod ipc;
pub(crate) mod keyboard;
pub(crate) mod layout;
pub(crate) mod paint;
pub(crate) mod parts;
pub(crate) mod pixels;
pub(crate) mod presence;
pub(crate) mod wheel;
#[expect(
    clippy::renamed_function_params,
    reason = "each handler names what it receives"
)]
pub(crate) mod wire;
