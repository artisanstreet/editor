use artisan_folders::Dialog;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::{
    Foundation::{E_ACCESSDENIED, ERROR_CANCELLED, S_FALSE},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    },
    UI::Shell::{
        FDE_OVERWRITE_RESPONSE, FDE_SHAREVIOLATION_RESPONSE, FDEOR_DEFAULT, FDESVR_DEFAULT,
        FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NODEREFERENCELINKS,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileDialog, IFileDialog2,
        IFileDialogEvents, IFileDialogEvents_Impl, IFileOpenDialog, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    },
};

use windows_core::{HSTRING, Interface, Ref, Result, implement, w};

fn local_path(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let selected = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Ok(PathBuf::from(selected))
    }
}

#[implement(IFileDialogEvents)]
struct Boundary {
    root: PathBuf,
}

impl Boundary {
    fn contains(&self, item: &IShellItem) -> Result<bool> {
        let path = local_path(item)?;
        Ok(path.starts_with(&self.root)
            && path.canonicalize()?.starts_with(self.root.canonicalize()?))
    }
}

impl IFileDialogEvents_Impl for Boundary_Impl {
    fn OnFolderChanging(
        &self,
        _: Ref<'_, IFileDialog>,
        psifolder: Ref<'_, IShellItem>,
    ) -> Result<()> {
        if self.contains(psifolder.ok()?)? {
            Ok(())
        } else {
            Err(E_ACCESSDENIED.into())
        }
    }

    fn OnFileOk(&self, pfd: Ref<'_, IFileDialog>) -> Result<()> {
        let item = unsafe { pfd.ok()?.GetResult()? };
        if self.contains(&item)? {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }

    fn OnFolderChange(&self, _: Ref<'_, IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnSelectionChange(&self, _: Ref<'_, IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnTypeChange(&self, _: Ref<'_, IFileDialog>) -> Result<()> {
        Ok(())
    }

    fn OnShareViolation(
        &self,
        _: Ref<'_, IFileDialog>,
        _: Ref<'_, IShellItem>,
    ) -> Result<FDE_SHAREVIOLATION_RESPONSE> {
        Ok(FDESVR_DEFAULT)
    }

    fn OnOverwrite(
        &self,
        _: Ref<'_, IFileDialog>,
        _: Ref<'_, IShellItem>,
    ) -> Result<FDE_OVERWRITE_RESPONSE> {
        Ok(FDEOR_DEFAULT)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("open the Windows project dialog")]
pub struct PanelError(#[from] windows_core::Error);

pub(super) fn choose(dialog: &Dialog) -> std::result::Result<Option<PathBuf>, PanelError> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let result = show(dialog);
    unsafe {
        CoUninitialize();
    }
    result.map_err(PanelError)
}

fn show(dialog: &Dialog) -> Result<Option<PathBuf>> {
    unsafe {
        let picker: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        picker.SetOptions(
            FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_DONTADDTORECENT
                | FOS_NOCHANGEDIR
                | FOS_NODEREFERENCELINKS,
        )?;
        picker.SetTitle(&HSTRING::from(dialog.title()))?;
        picker.SetOkButtonLabel(w!("Select folder"))?;
        let cookie = match dialog {
            Dialog::Local { .. } => None,
            Dialog::Remote { root, initial, .. } => {
                let item: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(root.as_os_str()), None)?;
                let first: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(initial.as_os_str()), None)?;
                picker.cast::<IFileDialog2>()?.SetNavigationRoot(&item)?;
                picker.SetFolder(&first)?;
                let boundary: IFileDialogEvents = Boundary {
                    root: local_path(&item)?,
                }
                .into();
                Some(picker.Advise(&boundary)?)
            }
        };
        let result = picker.Show(None);
        if let Some(cookie) = cookie {
            picker.Unadvise(cookie)?;
        }
        match result {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(error) => return Err(error),
        }
        local_path(&picker.GetResult()?).map(Some)
    }
}
