#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(feature = "profile")]
#[global_allocator]
static ALLOCATOR: tracy_client::ProfiledAllocator<std::alloc::System> =
    tracy_client::ProfiledAllocator::new(std::alloc::System, 16);

fn main() -> Result<(), editor_aqua::LaunchError> {
    editor_aqua::launch()
}
