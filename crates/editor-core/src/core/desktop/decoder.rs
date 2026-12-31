#[cfg(any(windows, target_vendor = "apple", target_arch = "wasm32", test))]
mod annex_b;
#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(windows, target_arch = "wasm32", test))]
mod ordering;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(windows)]
mod windows;
#[cfg(not(target_arch = "wasm32"))]
mod worker;
#[cfg(any(windows, target_os = "linux", test))]
mod yuv;

#[cfg(target_vendor = "apple")]
use apple as platform;
use artisan_api::desktop::shared::Extent;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_arch = "wasm32")]
use web as platform;
#[cfg(windows)]
use windows as platform;

pub(super) use platform::DecodeError;

pub(super) struct Decoder(platform::Decoder);

impl Decoder {
    pub(super) async fn available() -> bool {
        platform::available().await
    }

    pub(super) fn start(extent: Extent) -> Result<Self, DecodeError> {
        platform::Decoder::start(extent).map(Self)
    }

    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(
            clippy::needless_pass_by_ref_mut,
            reason = "only the browser decoder changes itself between frames"
        )
    )]
    pub(super) async fn decode(
        &mut self,
        access_unit: &[u8],
    ) -> Result<Option<Vec<u8>>, DecodeError> {
        self.0.decode(access_unit).await
    }
}
