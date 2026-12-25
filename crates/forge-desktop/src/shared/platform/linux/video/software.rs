use super::{Shape, yuv::Planes};
use openh264::{
    OpenH264API,
    encoder::{
        BitRate, Encoder as OpenH264, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode,
        UsageType, VuiConfig,
    },
    formats::YUVSlices,
};

const LARGEST: u32 = 36_864 * 256;
const FASTEST: u32 = 40_000_000;

#[derive(Debug, thiserror::Error)]
pub(super) enum SoftwareError {
    #[error("{width} by {height} is more than H.264 encodes without a graphics card")]
    TooLarge { width: u32, height: u32 },
    #[error("start the H.264 encoder")]
    Start(#[source] openh264::Error),
    #[error("encode a picture")]
    Encode(#[source] openh264::Error),
    #[error("the encoder returned nothing for a picture")]
    Nothing,
}

pub(super) struct Encoder(OpenH264);

impl std::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoder").finish_non_exhaustive()
    }
}

impl Encoder {
    pub(super) fn open(shape: Shape) -> Result<Self, SoftwareError> {
        let Shape {
            width,
            height,
            rate,
        } = shape;
        if width.saturating_mul(height) > LARGEST {
            return Err(SoftwareError::TooLarge { width, height });
        }
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(rate.min(FASTEST)))
            .max_frame_rate(FrameRate::from_hz(60.0))
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(false)
            .scene_change_detect(false)
            .intra_frame_period(IntraFramePeriod::auto())
            .vui(VuiConfig::bt709());
        OpenH264::with_api_config(OpenH264API::from_source(), config)
            .map(Self)
            .map_err(SoftwareError::Start)
    }

    pub(super) fn encode(&mut self, planes: &Planes, key: bool) -> Result<Vec<u8>, SoftwareError> {
        if key {
            self.0.force_intra_frame();
        }
        let source = YUVSlices::new(
            (&planes.luma, &planes.blue, &planes.red),
            (planes.width, planes.height),
            (planes.width, planes.width / 2, planes.width / 2),
        );
        let encoded = self.0.encode(&source).map_err(SoftwareError::Encode)?;
        let bytes = encoded.to_vec();
        if bytes.is_empty() {
            return Err(SoftwareError::Nothing);
        }
        Ok(bytes)
    }
}
