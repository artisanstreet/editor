use std::{ffi::c_void, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{E_NOINTERFACE, FARPROC, HMODULE},
        Media::MediaFoundation::{
            IMFActivate, IMFMediaBuffer, IMFMediaType, IMFSample, MF_VERSION, MFMediaType_Video,
            MFSTARTUP_LITE, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
            MFT_ENUM_FLAG_SORTANDFILTER, MFT_REGISTER_TYPE_INFO, MFVideoFormat_H264,
            MFVideoFormat_NV12,
        },
        System::{
            Com::{CoIncrementMTAUsage, CoTaskMemFree},
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{Error as OsError, GUID, HRESULT, PCSTR, s, w},
};

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateBuffer = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
type Enumerate = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut Option<IMFActivate>,
    *mut u32,
) -> HRESULT;

#[derive(Clone, Copy, Debug)]
pub(super) struct Foundation {
    media_type: Create,
    sample: Create,
    buffer: CreateBuffer,
    enumerate: Enumerate,
}

type Found = unsafe extern "system" fn() -> isize;

fn find(library: HMODULE, name: PCSTR) -> Result<Found, OsError> {
    let found: FARPROC = unsafe { GetProcAddress(library, name) };
    found.ok_or_else(OsError::from_thread)
}

unsafe fn object<T: windows::core::Interface>(raw: *mut c_void) -> Result<T, OsError> {
    if raw.is_null() {
        return Err(OsError::from_hresult(E_NOINTERFACE));
    }
    Ok(unsafe { T::from_raw(raw) })
}

fn load() -> Result<Foundation, OsError> {
    unsafe { CoIncrementMTAUsage() }?;
    let library = unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    let startup = unsafe { std::mem::transmute::<Found, Startup>(find(library, s!("MFStartup"))?) };
    let foundation = Foundation {
        media_type: unsafe {
            std::mem::transmute::<Found, Create>(find(library, s!("MFCreateMediaType"))?)
        },
        sample: unsafe {
            std::mem::transmute::<Found, Create>(find(library, s!("MFCreateSample"))?)
        },
        buffer: unsafe {
            std::mem::transmute::<Found, CreateBuffer>(find(library, s!("MFCreateMemoryBuffer"))?)
        },
        enumerate: unsafe {
            std::mem::transmute::<Found, Enumerate>(find(library, s!("MFTEnumEx"))?)
        },
    };
    unsafe { startup(MF_VERSION, MFSTARTUP_LITE) }.ok()?;
    Ok(foundation)
}

impl Foundation {
    pub(super) fn get() -> Result<Self, OsError> {
        static LOADED: OnceLock<Result<Foundation, OsError>> = OnceLock::new();
        LOADED.get_or_init(load).clone()
    }

    pub(super) fn media_type(self) -> Result<IMFMediaType, OsError> {
        let mut raw = std::ptr::null_mut();
        unsafe { (self.media_type)(&raw mut raw) }.ok()?;
        unsafe { object(raw) }
    }

    pub(super) fn sample(self) -> Result<IMFSample, OsError> {
        let mut raw = std::ptr::null_mut();
        unsafe { (self.sample)(&raw mut raw) }.ok()?;
        unsafe { object(raw) }
    }

    pub(super) fn buffer(self, bytes: u32) -> Result<IMFMediaBuffer, OsError> {
        let mut raw = std::ptr::null_mut();
        unsafe { (self.buffer)(bytes, &raw mut raw) }.ok()?;
        unsafe { object(raw) }
    }

    pub(super) fn encoders(self) -> Result<Vec<IMFActivate>, OsError> {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };
        let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        let mut found: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        unsafe {
            (self.enumerate)(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags.0.cast_unsigned(),
                &raw const input,
                &raw const output,
                &raw mut found,
                &raw mut count,
            )
        }
        .ok()?;
        if found.is_null() {
            return Ok(Vec::new());
        }
        let encoders = (0..count as usize)
            .filter_map(|index| unsafe { found.add(index).read() })
            .collect();
        unsafe { CoTaskMemFree(Some(found.cast_const().cast())) };
        Ok(encoders)
    }
}
