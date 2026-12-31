use super::{
    annex_b::{AccessUnit, Parameters},
    ordering::shown_at_once,
};
use artisan_api::desktop::shared::Extent;
use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use tokio::sync::oneshot;
use wasm_bindgen::{Clamped, JsCast as _, JsValue, closure::Closure, prelude::wasm_bindgen};
use wasm_bindgen_futures::JsFuture;

const FRAME_MICROSECONDS: f64 = 16_667.0;
const PROBED_CODEC: &str = "avc1.42e028";

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = VideoDecoder)]
    type VideoDecoder;

    #[wasm_bindgen(constructor, catch, js_class = "VideoDecoder")]
    fn new(options: &Object) -> Result<VideoDecoder, JsValue>;

    #[wasm_bindgen(static_method_of = VideoDecoder, catch, js_class = "VideoDecoder", js_name = isConfigSupported)]
    fn is_config_supported(config: &Object) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn configure(this: &VideoDecoder, config: &Object) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch)]
    fn decode(this: &VideoDecoder, chunk: &EncodedVideoChunk) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch)]
    fn close(this: &VideoDecoder) -> Result<(), JsValue>;

    #[wasm_bindgen(js_name = EncodedVideoChunk)]
    type EncodedVideoChunk;

    #[wasm_bindgen(constructor, catch, js_class = "EncodedVideoChunk")]
    fn new(options: &Object) -> Result<EncodedVideoChunk, JsValue>;

    #[wasm_bindgen(js_name = VideoFrame)]
    type VideoFrame;

    #[wasm_bindgen(method)]
    fn close(this: &VideoFrame);

    #[wasm_bindgen(js_name = OffscreenCanvas)]
    type OffscreenCanvas;

    #[wasm_bindgen(constructor, catch, js_class = "OffscreenCanvas")]
    fn new(width: u32, height: u32) -> Result<OffscreenCanvas, JsValue>;

    #[wasm_bindgen(method, catch, js_name = getContext)]
    fn get_context(
        this: &OffscreenCanvas,
        kind: &str,
        options: &Object,
    ) -> Result<Option<Drawing>, JsValue>;

    type Drawing;

    #[wasm_bindgen(method, catch, js_name = drawImage)]
    fn draw_image(this: &Drawing, frame: &VideoFrame, x: f64, y: f64) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, js_name = getImageData)]
    fn get_image_data(
        this: &Drawing,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<Pixels, JsValue>;

    type Pixels;

    #[wasm_bindgen(method, getter)]
    fn data(this: &Pixels) -> Clamped<Vec<u8>>;
}

#[derive(Debug, thiserror::Error)]
pub(in crate::core::desktop) enum DecodeError {
    #[error("{step} for the remote video: {reason}")]
    Browser { step: &'static str, reason: String },
    #[error("the remote video started without its parameters")]
    Parameters,
    #[error("the video decoder stopped")]
    Stopped,
}

fn at(step: &'static str) -> impl Fn(JsValue) -> DecodeError {
    move |error| DecodeError::Browser {
        step,
        reason: format!("{error:?}"),
    }
}

fn object(entries: &[(&str, JsValue)]) -> Object {
    let pairs = entries
        .iter()
        .map(|(name, value)| Array::of2(&JsValue::from_str(name), value))
        .collect::<Array>();
    Object::from_entries(&pairs).expect("invariant: named values build an object")
}

fn config(codec: &str) -> Object {
    object(&[
        ("codec", JsValue::from_str(codec)),
        ("optimizeForLatency", JsValue::TRUE),
    ])
}

pub(super) async fn available() -> bool {
    let missing = |name: &str| {
        Reflect::get(&js_sys::global(), &JsValue::from_str(name))
            .map_or(true, |value| value.is_undefined())
    };
    if missing("VideoDecoder") || missing("OffscreenCanvas") {
        return false;
    }
    let supported = async {
        let answer =
            JsFuture::from(VideoDecoder::is_config_supported(&config(PROBED_CODEC))?).await?;
        Reflect::get(&answer, &JsValue::from_str("supported"))
    };
    match supported.await {
        Ok(supported) => supported.is_truthy(),
        Err(error) => {
            tracing::debug!(?error, "find a decoder for remote desktop video");
            false
        }
    }
}

type Answer = oneshot::Sender<Result<VideoFrame, String>>;
type Waiting = Rc<RefCell<VecDeque<Answer>>>;

struct Running {
    parameters: Parameters,
    decoder: VideoDecoder,
    waiting: Waiting,
    _output: Closure<dyn FnMut(VideoFrame)>,
    _error: Closure<dyn FnMut(JsValue)>,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Err(error) = self.decoder.close() {
            tracing::debug!(?error, "close the video decoder");
        }
    }
}

pub(super) struct Decoder {
    extent: Extent,
    drawing: Drawing,
    running: Option<Running>,
    frames: f64,
}

fn answer(waiting: &Waiting, result: Result<VideoFrame, String>) {
    let next = waiting.borrow_mut().pop_front();
    let unwanted = match next {
        Some(next) => next.send(result).err(),
        None => Some(result),
    };
    if let Some(Ok(frame)) = unwanted {
        frame.close();
    }
}

impl Running {
    fn open(parameters: Parameters) -> Result<Self, DecodeError> {
        let failed = at("open the decoder");
        let waiting = Waiting::default();
        let shown = Rc::clone(&waiting);
        let output = Closure::<dyn FnMut(VideoFrame)>::new(move |frame| {
            answer(&shown, Ok(frame));
        });
        let broken = Rc::clone(&waiting);
        let error = Closure::<dyn FnMut(JsValue)>::new(move |error: JsValue| {
            answer(&broken, Err(format!("{error:?}")));
        });
        let options = object(&[
            ("output", output.as_ref().unchecked_ref::<Function>().into()),
            ("error", error.as_ref().unchecked_ref::<Function>().into()),
        ]);
        let decoder = VideoDecoder::new(&options).map_err(&failed)?;
        decoder
            .configure(&config(&parameters.codec()))
            .map_err(&failed)?;
        Ok(Self {
            parameters,
            decoder,
            waiting,
            _output: output,
            _error: error,
        })
    }
}

impl Decoder {
    pub(super) fn start(extent: Extent) -> Result<Self, DecodeError> {
        let failed = at("prepare a picture");
        let drawing = OffscreenCanvas::new(extent.width, extent.height)
            .map_err(&failed)?
            .get_context("2d", &object(&[("willReadFrequently", JsValue::TRUE)]))
            .map_err(&failed)?
            .ok_or(DecodeError::Stopped)?;
        Ok(Self {
            extent,
            drawing,
            running: None,
            frames: 0.0,
        })
    }

    pub(super) async fn decode(
        &mut self,
        access_unit: &[u8],
    ) -> Result<Option<Vec<u8>>, DecodeError> {
        let parameters = AccessUnit::split(access_unit).parameters();
        let key = parameters.is_some();
        if let Some(parameters) = parameters
            && self
                .running
                .as_ref()
                .is_none_or(|running| running.parameters != parameters)
        {
            self.running = Some(Running::open(parameters)?);
        }
        let running = self.running.as_ref().ok_or(DecodeError::Parameters)?;
        let chunk = EncodedVideoChunk::new(&object(&[
            ("type", JsValue::from_str(if key { "key" } else { "delta" })),
            (
                "timestamp",
                JsValue::from_f64(self.frames * FRAME_MICROSECONDS),
            ),
            (
                "data",
                Uint8Array::from(&*shown_at_once(access_unit)).into(),
            ),
        ]))
        .map_err(at("send video to the decoder"))?;
        self.frames += 1.0;
        let (sender, frame) = oneshot::channel();
        running.waiting.borrow_mut().push_back(sender);
        running
            .decoder
            .decode(&chunk)
            .map_err(at("decode a frame"))?;
        let frame = crate::core::runtime::timeout(std::time::Duration::from_secs(2), frame)
            .await
            .map_err(|error| DecodeError::Browser {
                step: "wait for a frame",
                reason: error.to_string(),
            })?
            .map_err(|error| {
                tracing::debug!(%error, "the video decoder dropped a frame");
                DecodeError::Stopped
            })?
            .map_err(|reason| DecodeError::Browser {
                step: "decode a frame",
                reason,
            })?;
        let failed = at("read a frame");
        let drawn = self.drawing.draw_image(&frame, 0.0, 0.0);
        frame.close();
        drawn.map_err(&failed)?;
        let pixels = self
            .drawing
            .get_image_data(
                0.0,
                0.0,
                f64::from(self.extent.width),
                f64::from(self.extent.height),
            )
            .map_err(&failed)?;
        Ok(Some(pixels.data().0))
    }
}
