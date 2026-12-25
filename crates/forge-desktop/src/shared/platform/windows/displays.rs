use super::desktop::text;
use artisan_api::desktop::shared::{
    At, Display, DisplayId, Displays, Extent, InvalidDisplays, Position, Rotation, Scale,
};
use std::collections::BTreeMap;
use windows::{
    Win32::{
        Devices::Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
            DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
            DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
            QueryDisplayConfig,
        },
        Foundation::{LPARAM, LUID, RECT},
        Graphics::Gdi::{
            DEVMODEW, DMDO_90, DMDO_180, DMDO_270, EDS_ROTATEDMODE, ENUM_CURRENT_SETTINGS,
            EnumDisplayMonitors, EnumDisplaySettingsExW, GetMonitorInfoW, HDC, HMONITOR,
            MONITORINFOEXW,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::MONITORINFOF_PRIMARY,
        },
    },
    core::{BOOL, Error as OsError, PCWSTR},
};

const DEFAULT_WHITE: u32 = 1000;

#[derive(Debug, thiserror::Error)]
pub(super) enum DisplaysError {
    #[error("list the displays")]
    List(#[source] OsError),
    #[error("describe the display {device}")]
    Describe {
        device: String,
        #[source]
        source: InvalidDisplays,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Hardware {
    path: String,
    name: String,
    pub(super) white: u32,
}

#[derive(Clone, Debug)]
pub(super) struct Screen {
    pub(super) display: Display,
    pub(super) device: String,
    pub(super) white: u32,
    primary: bool,
}

fn size<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("invariant: Win32 structures fit in u32")
}

const fn header(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
    bytes: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: bytes,
        adapterId: adapter,
        id,
    }
}

fn ask<T>(packet: &mut T) -> bool {
    unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(packet).cast()) == 0 }
}

fn paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    let (mut path_count, mut mode_count) = (0, 0);
    let sized = unsafe {
        GetDisplayConfigBufferSizes(
            QDC_ONLY_ACTIVE_PATHS,
            &raw mut path_count,
            &raw mut mode_count,
        )
    };
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    let queried = sized.ok().and_then(|()| {
        unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut path_count,
                paths.as_mut_ptr(),
                &raw mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        }
        .ok()
    });
    if let Err(error) = queried {
        tracing::debug!(%error, "read the names of the displays");
        return Vec::new();
    }
    paths.truncate(path_count as usize);
    paths
}

fn hardware() -> BTreeMap<String, Hardware> {
    paths()
        .into_iter()
        .filter_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    path.sourceInfo.adapterId,
                    path.sourceInfo.id,
                    size::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                ),
                ..DISPLAYCONFIG_SOURCE_DEVICE_NAME::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: header(
                    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    path.targetInfo.adapterId,
                    path.targetInfo.id,
                    size::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
                ),
                ..DISPLAYCONFIG_TARGET_DEVICE_NAME::default()
            };
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: header(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    path.targetInfo.adapterId,
                    path.targetInfo.id,
                    size::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
                ),
                ..DISPLAYCONFIG_SDR_WHITE_LEVEL::default()
            };
            if !ask(&mut source) || !ask(&mut target) {
                return None;
            }
            let white = if ask(&mut white) && white.SDRWhiteLevel > 0 {
                white.SDRWhiteLevel
            } else {
                DEFAULT_WHITE
            };
            Some((
                text(&source.viewGdiDeviceName),
                Hardware {
                    path: text(&target.monitorDevicePath),
                    name: text(&target.monitorFriendlyDeviceName),
                    white,
                },
            ))
        })
        .collect()
}

unsafe extern "system" fn collect(
    monitor: HMONITOR,
    _context: HDC,
    _area: *mut RECT,
    found: LPARAM,
) -> BOOL {
    unsafe {
        &mut *std::ptr::with_exposed_provenance_mut::<Vec<HMONITOR>>(found.0.cast_unsigned())
    }
    .push(monitor);
    true.into()
}

fn monitors() -> Result<Vec<HMONITOR>, OsError> {
    let mut found: Vec<HMONITOR> = Vec::new();
    let address = (&raw mut found).expose_provenance().cast_signed();
    unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(address)) }.ok()?;
    Ok(found)
}

fn rotation(device: &[u16]) -> Rotation {
    let mut mode = DEVMODEW {
        dmSize: u16::try_from(size_of::<DEVMODEW>())
            .expect("invariant: a display mode fits in u16"),
        ..DEVMODEW::default()
    };
    if !unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(device.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &raw mut mode,
            EDS_ROTATEDMODE,
        )
    }
    .as_bool()
    {
        return Rotation::Upright;
    }
    match unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation } {
        DMDO_90 => Rotation::Quarter,
        DMDO_180 => Rotation::Half,
        DMDO_270 => Rotation::ThreeQuarters,
        _ => Rotation::Upright,
    }
}

fn scale(monitor: HMONITOR) -> Scale {
    let (mut across, mut down) = (96, 96);
    if let Err(error) =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut across, &raw mut down) }
    {
        tracing::debug!(%error, "read the scale of a display");
    }
    let percent = u16::try_from((across * 100 / 96).clamp(25, 1000))
        .expect("invariant: a clamped display scale fits in u16");
    Scale::try_from(percent).expect("invariant: a clamped display scale is in range")
}

fn describe(monitor: HMONITOR, hardware: &BTreeMap<String, Hardware>) -> Option<Screen> {
    let mut information = MONITORINFOEXW::default();
    information.monitorInfo.cbSize = size::<MONITORINFOEXW>();
    if !unsafe { GetMonitorInfoW(monitor, (&raw mut information).cast()) }.as_bool() {
        return None;
    }
    let device = text(&information.szDevice);
    let area = information.monitorInfo.rcMonitor;
    let extent = Extent {
        width: (area.right - area.left).unsigned_abs(),
        height: (area.bottom - area.top).unsigned_abs(),
    };
    if extent.width == 0 || extent.height == 0 {
        return None;
    }
    let known = hardware.get(&device);
    let identity = known.map_or(device.as_str(), |known| known.path.as_str());
    Some(Screen {
        display: Display {
            id: DisplayId::stable(if identity.is_empty() {
                &device
            } else {
                identity
            }),
            name: known
                .map(|known| known.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| device.trim_start_matches(r"\\.\").to_owned()),
            position: Position {
                x: area.left,
                y: area.top,
            },
            pixels: extent,
            scale: scale(monitor),
            rotation: rotation(&information.szDevice),
        },
        device,
        white: known.map_or(DEFAULT_WHITE, |known| known.white),
        primary: information.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

pub(super) fn read() -> Result<Vec<Screen>, DisplaysError> {
    let hardware = hardware();
    Ok(monitors()
        .map_err(DisplaysError::List)?
        .into_iter()
        .filter_map(|monitor| describe(monitor, &hardware))
        .collect())
}

pub(super) fn list(screens: &[Screen]) -> Result<Option<Displays>, DisplaysError> {
    let Some(first) = screens.first() else {
        return Ok(None);
    };
    let primary = screens
        .iter()
        .find(|screen| screen.primary)
        .unwrap_or(first);
    Displays::new(
        primary.display.id,
        screens
            .iter()
            .map(|screen| screen.display.clone())
            .collect(),
    )
    .map(Some)
    .map_err(|source| DisplaysError::Describe {
        device: primary.device.clone(),
        source,
    })
}

pub(super) fn locate(displays: &Displays, x: i32, y: i32) -> Option<At> {
    displays.all().iter().find_map(|display| {
        let across = u32::try_from(x.checked_sub(display.position.x)?);
        let down = u32::try_from(y.checked_sub(display.position.y)?);
        let (Ok(across), Ok(down)) = (across, down) else {
            return None;
        };
        (across < display.pixels.width && down < display.pixels.height).then_some(At {
            display: display.id,
            x: across,
            y: down,
        })
    })
}

pub(super) fn place(displays: &Displays, at: At) -> Option<(i32, i32)> {
    let display = displays.find(at.display)?;
    let at = at.within(display.pixels);
    let offset = |value: u32| {
        i32::try_from(value).expect("invariant: a point inside a display fits the desktop")
    };
    Some((
        display.position.x + offset(at.x),
        display.position.y + offset(at.y),
    ))
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/windows/displays.rs"]
mod tests;
