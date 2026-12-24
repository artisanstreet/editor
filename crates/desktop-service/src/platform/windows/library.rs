use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

pub(super) fn restrict() {
    if let Err(error) = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        unreachable!("invariant: Windows can limit library loading to its own folder: {error}");
    }
}
