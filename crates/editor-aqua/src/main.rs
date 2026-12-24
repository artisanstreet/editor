#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![cfg_attr(target_arch = "wasm32", no_main)]

#[cfg(target_arch = "wasm32")]
pub use editor_aqua::start;

#[cfg(feature = "profile")]
#[global_allocator]
static ALLOCATOR: tracy_client::ProfiledAllocator<std::alloc::System> =
    tracy_client::ProfiledAllocator::new(std::alloc::System, 16);

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), editor_aqua::LaunchError> {
    editor_aqua::launch()
}
