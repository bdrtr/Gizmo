//! An image decoded by the browser, on a thread of the browser's (WebCodecs' `ImageDecoder`).
//!
//! The game has one thread there, and decoding a 4096² image on it holds a frame for a quarter of a second.
//! [`start`] hands the file over and what it gives is a future; the pixels stay the browser's until they are
//! taken, a stretch at a time ([`Decoding::rgba`]).
//!
//! What it does not take is the engine's own decoder's: a small image (no frame is lost to it), a kind the two
//! would read differently ([`takes`]), a browser without `ImageDecoder` or a page not served securely, a file it
//! cannot read. A PNG comes out as the engine's decoder has it, to the byte. A JPEG with halved colour is a
//! little different at sharp edges of colour, as from any two decoders.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use js_sys::{Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use super::image_kind::takes;
use super::pace::Pace;

#[wasm_bindgen]
extern "C" {
    type ImageDecoder;
    #[wasm_bindgen(constructor, catch)]
    fn new(init: &Object) -> Result<ImageDecoder, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn decode(this: &ImageDecoder) -> Result<Promise, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn close(this: &ImageDecoder) -> Result<(), JsValue>;

    type VideoFrame;
    #[wasm_bindgen(method, getter)]
    fn format(this: &VideoFrame) -> Option<String>;
    #[wasm_bindgen(method, getter, js_name = visibleRect)]
    fn visible_rect(this: &VideoFrame) -> JsValue;
    #[wasm_bindgen(method, catch, js_name = allocationSize)]
    fn allocation_size(this: &VideoFrame, options: &Object) -> Result<f64, JsValue>;
    #[wasm_bindgen(method, catch, js_name = copyTo)]
    fn copy_to(this: &VideoFrame, into: &Uint8Array, options: &Object) -> Result<Promise, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn close(this: &VideoFrame) -> Result<(), JsValue>;
}

/// How the four bytes of a pixel lie.
#[derive(Clone, Copy)]
struct Order {
    blue_first: bool,
    opaque: bool,
}

/// A decoded image, its bytes under `id` in [`PIXELS`].
pub(crate) struct Decoded {
    id: u32,
    width: u32,
    height: u32,
    order: Order,
}

impl Drop for Decoded {
    fn drop(&mut self) {
        let _ = PIXELS.try_with(|pixels| pixels.borrow_mut().remove(&self.id));
    }
}

thread_local! {
    /// What the browser has decoded and nobody has taken yet: a JavaScript value is its thread's own, and an
    /// import is `Send`.
    static PIXELS: RefCell<HashMap<u32, Uint8Array>> = RefCell::default();
}

static NEXT: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
struct State {
    /// `Some(None)` where the browser would not.
    done: Option<Option<Decoded>>,
    waker: Option<Waker>,
}

/// An image on its way.
pub(crate) struct Decoding(Arc<Mutex<State>>);

/// Hands an encoded image to the browser, if it is one for it.
pub(crate) fn start(bytes: &[u8]) -> Option<Decoding> {
    let mime = takes(bytes)?;
    let file = Uint8Array::from(bytes);
    let state = Arc::new(Mutex::new(State::default()));
    let theirs = state.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let decoded = match decode(&file, mime).await {
            Ok(decoded) => Some(decoded),
            Err(e) => {
                tracing::debug!("the browser would not decode an image: {e:?}");
                None
            }
        };
        let mut state = theirs.lock().unwrap_or_else(|e| e.into_inner());
        state.done = Some(decoded);
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    });
    Some(Decoding(state))
}

fn options(entries: &[(&str, JsValue)]) -> Result<Object, JsValue> {
    let object = Object::new();
    for (key, value) in entries {
        Reflect::set(&object, &JsValue::from_str(key), value)?;
    }
    Ok(object)
}

async fn decode(file: &Uint8Array, mime: &str) -> Result<Decoded, JsValue> {
    // (its colours as they are written, as the engine's decoder leaves them)
    let decoder = ImageDecoder::new(&options(&[
        ("data", file.into()),
        ("type", mime.into()),
        ("premultiplyAlpha", "none".into()),
        ("colorSpaceConversion", "none".into()),
    ])?)?;
    let result = JsFuture::from(decoder.decode()?).await;
    let _ = decoder.close();
    let frame: VideoFrame = Reflect::get(&result?, &"image".into())?.unchecked_into();
    let decoded = read(&frame).await;
    let _ = frame.close();
    decoded
}

async fn read(frame: &VideoFrame) -> Result<Decoded, JsValue> {
    let rect = frame.visible_rect();
    let side = |name: &str| -> Result<u32, JsValue> {
        let side = Reflect::get(&rect, &name.into())?.as_f64();
        side.map(|x| x as u32).ok_or_else(|| "no size".into())
    };
    let (width, height) = (side("width")?, side("height")?);
    let format = frame.format().unwrap_or_default();
    // What is pixels already is copied as it is: asked for as RGBA, one with alpha comes back multiplied by it
    // and divided again, and what is under a low alpha is lost.
    let (order, how) = match format.as_str() {
        "RGBA" | "RGBX" | "BGRA" | "BGRX" => (
            Order {
                blue_first: format.starts_with('B'),
                opaque: format.ends_with('X'),
            },
            Object::new(),
        ),
        "I420" | "I422" | "I444" | "NV12" => (
            Order {
                blue_first: false,
                opaque: true,
            },
            options(&[("format", "RGBA".into())])?,
        ),
        _ => return Err(format!("pixels as '{format}'").into()),
    };
    let size = frame.allocation_size(&how)?;
    if size != f64::from(width) * f64::from(height) * 4.0 || size == 0.0 {
        return Err(format!("{size} bytes for {width}x{height}").into());
    }
    let pixels = Uint8Array::new_with_length(size as u32);
    JsFuture::from(frame.copy_to(&pixels, &how)?).await?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    PIXELS.with_borrow_mut(|all| all.insert(id, pixels));
    Ok(Decoded {
        id,
        width,
        height,
        order,
    })
}

impl Future for Decoding {
    type Output = Option<Decoded>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match state.done.take() {
            Some(done) => Poll::Ready(done),
            None => {
                state.waker = Some(context.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl Decoding {
    /// The image as RGBA8, with its width and height, or `None` where the browser would not: the engine's
    /// decoder is to try it, and to say what is wrong with it.
    pub(crate) async fn rgba(self, pace: &Pace) -> Option<(Vec<u8>, u32, u32)> {
        const PIECE: u32 = 2 << 20;
        let decoded = self.await?;
        let source = PIXELS.with_borrow(|all| all.get(&decoded.id).cloned())?;
        let size = source.length();
        drop(source);
        let mut out = Vec::new();
        out.try_reserve_exact(size as usize).ok()?;
        while (out.len() as u32) < size {
            pace.rest().await;
            let at = out.len();
            let end = size.min(at as u32 + PIECE);
            out.resize(end as usize, 0);
            PIXELS.with_borrow(|all| {
                let pixels = all.get(&decoded.id)?;
                pixels.subarray(at as u32, end).copy_to(&mut out[at..]);
                Some(())
            })?;
            let Order { blue_first, opaque } = decoded.order;
            for pixel in out[at..].as_chunks_mut::<4>().0 {
                if blue_first {
                    pixel.swap(0, 2);
                }
                if opaque {
                    pixel[3] = 255;
                }
            }
        }
        Some((out, decoded.width, decoded.height))
    }
}
