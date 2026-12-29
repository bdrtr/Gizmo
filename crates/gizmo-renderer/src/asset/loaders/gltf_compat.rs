//! A glTF file that requires `EXT_meshopt_compression` or `KHR_mesh_quantization`, rewritten as a
//! plain one the `gltf` crate imports.
//!
//! The `gltf` crate validates `extensionsRequired` and refuses both, and gltfpack and gltf-transform
//! write them by default. [`normalize`] decodes every compressed buffer view ([`super::meshopt`]),
//! widens every quantized `POSITION`, `NORMAL`, `TANGENT` and `TEXCOORD_n` accessor to floats (the
//! extension's dequantization: a normalized integer divided by its type's maximum, a signed one
//! clamped at −1), drops both from the extension lists and hands back one GLB: every buffer merged
//! into its binary chunk, and a `.gltf`'s external images moved into it, so it imports from a slice.
//!
//! A file that requires neither comes back as `None`, and is imported as it always was.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::meshopt::{self, Filter};
use crate::asset::pace::{at_once, Pace};

const MESHOPT: &str = "EXT_meshopt_compression";
const QUANT: &str = "KHR_mesh_quantization";

/// Why a file could not be rewritten.
#[derive(Debug)]
#[non_exhaustive]
pub enum CompatError {
    /// Not a GLB or a glTF JSON document.
    Format(String),
    /// A buffer the file names could not be read.
    Buffer(String),
    /// A compressed buffer view did not decode.
    Decode(meshopt::DecodeError),
}

impl std::fmt::Display for CompatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompatError::Format(m) => write!(f, "not a glTF file: {m}"),
            CompatError::Buffer(m) => write!(f, "glTF buffer: {m}"),
            CompatError::Decode(e) => write!(f, "{MESHOPT}: {e}"),
        }
    }
}

impl std::error::Error for CompatError {}

/// Splits a GLB into its JSON and its binary chunk; a `.gltf` is all JSON.
fn split(bytes: &[u8]) -> Result<(Value, Option<Vec<u8>>), CompatError> {
    if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        let rd = |o: usize| {
            u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]) as usize
        };
        let total = rd(8).min(bytes.len());
        let mut pos = 12;
        let (mut json, mut bin) = (None, None);
        while pos + 8 <= total {
            let (len, kind) = (rd(pos), rd(pos + 4));
            let body = bytes
                .get(pos + 8..pos + 8 + len)
                .ok_or_else(|| CompatError::Format("chunk past the end".into()))?;
            match kind {
                0x4E4F534A => json = Some(body),
                0x004E4942 => bin = Some(body.to_vec()),
                _ => {}
            }
            pos += 8 + len;
        }
        let json = json.ok_or_else(|| CompatError::Format("no JSON chunk".into()))?;
        let v = serde_json::from_slice(json).map_err(|e| CompatError::Format(e.to_string()))?;
        Ok((v, bin))
    } else {
        let v = serde_json::from_slice(bytes).map_err(|e| CompatError::Format(e.to_string()))?;
        Ok((v, None))
    }
}

fn requires(doc: &Value, ext: &str) -> bool {
    doc.get("extensionsRequired")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|e| e == ext))
}

fn usize_of(v: &Value, k: &str) -> Option<usize> {
    v.get(k).and_then(Value::as_u64).map(|n| n as usize)
}

/// `data:` URI bytes.
fn data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    base64_decode(payload)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        acc = (acc << 6) | val(c)?;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
        }
    }
    Some(out)
}

/// The bytes of buffer `i`: the GLB's binary chunk, a `data:` URI, a file beside `base`, or — a
/// buffer with no URI that only compressed views decode into (`fallback`) — `None`.
fn buffer_bytes(
    doc: &Value,
    i: usize,
    bin: &mut Option<Vec<u8>>,
    base: Option<&Path>,
) -> Result<Option<Vec<u8>>, CompatError> {
    let b = &doc["buffers"][i];
    match b.get("uri").and_then(Value::as_str) {
        None => {
            let fallback = b
                .pointer(&format!("/extensions/{MESHOPT}/fallback"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if i == 0 && !fallback {
                Ok(bin.take())
            } else {
                Ok(None)
            }
        }
        Some(uri) => {
            if let Some(d) = data_uri(uri) {
                return Ok(Some(d));
            }
            let base = base
                .ok_or_else(|| CompatError::Buffer(format!("{uri}: no folder to read it from")))?;
            gizmo_core::vfs::read(base.join(uri))
                .map(|b| Some(b.to_vec()))
                .map_err(|e| CompatError::Buffer(format!("{uri}: {e}")))
        }
    }
}

fn align4(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

/// Component size of an accessor component type.
fn component_size(ct: u64) -> usize {
    match ct {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        _ => 4,
    }
}

fn type_count(t: &str) -> usize {
    match t {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" | "MAT2" => 4,
        "MAT3" => 9,
        "MAT4" => 16,
        _ => 1,
    }
}

/// A quantized component as the extension reads it.
fn dequantize(ct: u64, normalized: bool, raw: &[u8]) -> f32 {
    let v = match ct {
        5120 => raw[0] as i8 as f32,
        5121 => raw[0] as f32,
        5122 => i16::from_le_bytes([raw[0], raw[1]]) as f32,
        5123 => u16::from_le_bytes([raw[0], raw[1]]) as f32,
        5125 => u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as f32,
        _ => return f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
    };
    if !normalized {
        return v;
    }
    match ct {
        5120 => (v / 127.0).max(-1.0),
        5121 => v / 255.0,
        5122 => (v / 32767.0).max(-1.0),
        5123 => v / 65535.0,
        _ => v,
    }
}

fn dequantize_value(ct: u64, normalized: bool, v: &Value) -> Value {
    let x = v.as_f64().unwrap_or(0.0) as f32;
    let raw: Vec<u8> = match ct {
        5120 => vec![x as i8 as u8],
        5121 => vec![x as u8],
        5122 => (x as i16).to_le_bytes().to_vec(),
        5123 => (x as u16).to_le_bytes().to_vec(),
        5125 => (x as u32).to_le_bytes().to_vec(),
        _ => return v.clone(),
    };
    json!(dequantize(ct, normalized, &raw) as f64)
}

/// Rewrites a file that requires `EXT_meshopt_compression` or `KHR_mesh_quantization` as a plain GLB.
/// `None` for a file that requires neither. `base` is the folder a `.gltf`'s external files are in.
pub fn normalize(bytes: &[u8], base: Option<&Path>) -> Result<Option<Vec<u8>>, CompatError> {
    let (mut doc, mut bin) = split(bytes)?;
    if !requires(&doc, MESHOPT) && !requires(&doc, QUANT) {
        return Ok(None);
    }
    let n_buffers = doc
        .get("buffers")
        .and_then(Value::as_array)
        .map_or(0, |a| a.len());
    let mut sources: Vec<Option<Vec<u8>>> = Vec::with_capacity(n_buffers);
    for i in 0..n_buffers {
        sources.push(buffer_bytes(&doc, i, &mut bin, base)?);
    }
    let mut out: Vec<u8> = Vec::new();
    // Buffer views, each decoded or copied into the one output buffer.
    let views = doc
        .get("bufferViews")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut new_views: Vec<Value> = Vec::with_capacity(views.len());
    for view in &views {
        let mut nv = view.as_object().cloned().unwrap_or_default();
        let ext = view.pointer(&format!("/extensions/{MESHOPT}")).cloned();
        let bytes: Vec<u8> = if let Some(e) = ext {
            let src = usize_of(&e, "buffer")
                .ok_or_else(|| CompatError::Format("compressed view without a buffer".into()))?;
            let off = usize_of(&e, "byteOffset").unwrap_or(0);
            let len = usize_of(&e, "byteLength")
                .ok_or_else(|| CompatError::Format("compressed view without a length".into()))?;
            let stride = usize_of(&e, "byteStride")
                .ok_or_else(|| CompatError::Format("compressed view without a stride".into()))?;
            let count = usize_of(&e, "count")
                .ok_or_else(|| CompatError::Format("compressed view without a count".into()))?;
            let data = sources
                .get(src)
                .and_then(|s| s.as_deref())
                .ok_or_else(|| CompatError::Buffer(format!("buffer {src} has no data")))?;
            let data = data
                .get(off..off + len)
                .ok_or_else(|| CompatError::Buffer("compressed view past its buffer".into()))?;
            let mode = e
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("ATTRIBUTES");
            let filter =
                Filter::from_name(e.get("filter").and_then(Value::as_str).unwrap_or("NONE"))
                    .ok_or_else(|| CompatError::Format("unknown filter".into()))?;
            match mode {
                "ATTRIBUTES" => {
                    let mut v = meshopt::decode_vertex_buffer(count, stride, data)
                        .map_err(CompatError::Decode)?;
                    meshopt::decode_filter(filter, &mut v, count, stride)
                        .map_err(CompatError::Decode)?;
                    v
                }
                "TRIANGLES" | "INDICES" => {
                    let idx = if mode == "TRIANGLES" {
                        meshopt::decode_index_buffer(count, data)
                    } else {
                        meshopt::decode_index_sequence(count, data)
                    }
                    .map_err(CompatError::Decode)?;
                    match stride {
                        2 => idx.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect(),
                        4 => idx.iter().flat_map(|i| i.to_le_bytes()).collect(),
                        _ => return Err(CompatError::Decode(meshopt::DecodeError::Invalid)),
                    }
                }
                _ => return Err(CompatError::Format(format!("unknown mode {mode}"))),
            }
        } else {
            let src = usize_of(view, "buffer").unwrap_or(0);
            let off = usize_of(view, "byteOffset").unwrap_or(0);
            let len = usize_of(view, "byteLength").unwrap_or(0);
            match sources.get(src).and_then(|s| s.as_deref()) {
                Some(d) => d
                    .get(off..off + len)
                    .ok_or_else(|| CompatError::Buffer("view past its buffer".into()))?
                    .to_vec(),
                // A view of the fallback buffer that nothing decodes into: zeros.
                None => vec![0u8; len],
            }
        };
        align4(&mut out);
        nv.insert("buffer".into(), json!(0));
        nv.insert("byteOffset".into(), json!(out.len()));
        nv.insert("byteLength".into(), json!(bytes.len()));
        if let Some(exts) = nv.get_mut("extensions").and_then(Value::as_object_mut) {
            exts.remove(MESHOPT);
            if exts.is_empty() {
                nv.remove("extensions");
            }
        }
        out.extend_from_slice(&bytes);
        new_views.push(Value::Object(nv));
    }
    // Quantized vertex attributes, widened to floats in new views.
    let mut widen: Vec<usize> = Vec::new();
    if let Some(meshes) = doc.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            for prim in mesh
                .get("primitives")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let mut attr_sets: Vec<&Value> = prim.get("attributes").into_iter().collect();
                attr_sets.extend(
                    prim.get("targets")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                );
                for attrs in attr_sets {
                    for (name, idx) in attrs.as_object().into_iter().flatten() {
                        if (name == "POSITION"
                            || name == "NORMAL"
                            || name == "TANGENT"
                            || name.starts_with("TEXCOORD_"))
                            && idx.as_u64().is_some()
                        {
                            widen.push(idx.as_u64().unwrap() as usize);
                        }
                    }
                }
            }
        }
    }
    widen.sort_unstable();
    widen.dedup();
    let mut accessors = doc
        .get("accessors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for ai in widen {
        let Some(acc) = accessors.get_mut(ai) else {
            continue;
        };
        let ct = acc
            .get("componentType")
            .and_then(Value::as_u64)
            .unwrap_or(5126);
        if ct == 5126 {
            continue;
        }
        let normalized = acc
            .get("normalized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let count = usize_of(acc, "count").unwrap_or(0);
        let comps = type_count(acc.get("type").and_then(Value::as_str).unwrap_or("SCALAR"));
        let csize = component_size(ct);
        let mut floats: Vec<u8> = Vec::with_capacity(count * comps * 4);
        if let Some(bv) = usize_of(acc, "bufferView") {
            let view = &new_views[bv];
            let base_off = usize_of(view, "byteOffset").unwrap_or(0)
                + usize_of(acc, "byteOffset").unwrap_or(0);
            let stride = usize_of(view, "byteStride").unwrap_or(comps * csize);
            for i in 0..count {
                for c in 0..comps {
                    let o = base_off + i * stride + c * csize;
                    let raw = out
                        .get(o..o + csize)
                        .ok_or_else(|| CompatError::Buffer("accessor past its view".into()))?;
                    floats.extend_from_slice(&dequantize(ct, normalized, raw).to_le_bytes());
                }
            }
        } else {
            floats.resize(count * comps * 4, 0);
        }
        align4(&mut out);
        let at = out.len();
        out.extend_from_slice(&floats);
        new_views.push(json!({ "buffer": 0, "byteOffset": at, "byteLength": floats.len() }));
        let obj = acc.as_object_mut().unwrap();
        obj.insert("bufferView".into(), json!(new_views.len() - 1));
        obj.insert("byteOffset".into(), json!(0));
        obj.insert("componentType".into(), json!(5126));
        obj.remove("normalized");
        for k in ["min", "max"] {
            if let Some(a) = obj.get(k).and_then(Value::as_array).cloned() {
                obj.insert(
                    k.into(),
                    Value::Array(
                        a.iter()
                            .map(|v| dequantize_value(ct, normalized, v))
                            .collect(),
                    ),
                );
            }
        }
    }
    // A `.gltf`'s external images, into the buffer: the result imports from a slice.
    if let Some(images) = doc.get_mut("images").and_then(Value::as_array_mut) {
        for img in images.iter_mut() {
            let Some(uri) = img.get("uri").and_then(Value::as_str).map(str::to_string) else {
                continue;
            };
            if uri.starts_with("data:") {
                continue;
            }
            let base = base
                .ok_or_else(|| CompatError::Buffer(format!("{uri}: no folder to read it from")))?;
            let data = gizmo_core::vfs::read(base.join(&uri))
                .map_err(|e| CompatError::Buffer(format!("{uri}: {e}")))?;
            align4(&mut out);
            let at = out.len();
            out.extend_from_slice(&data);
            new_views.push(json!({ "buffer": 0, "byteOffset": at, "byteLength": data.len() }));
            let mime = if uri.to_ascii_lowercase().ends_with(".png") {
                "image/png"
            } else {
                "image/jpeg"
            };
            let o = img.as_object_mut().unwrap();
            o.remove("uri");
            o.insert("bufferView".into(), json!(new_views.len() - 1));
            o.insert("mimeType".into(), json!(mime));
        }
    }
    align4(&mut out);
    let root = doc
        .as_object_mut()
        .ok_or_else(|| CompatError::Format("document is not an object".into()))?;
    root.insert("bufferViews".into(), Value::Array(new_views));
    root.insert("accessors".into(), Value::Array(accessors));
    root.insert("buffers".into(), json!([{ "byteLength": out.len() }]));
    for list in ["extensionsRequired", "extensionsUsed"] {
        if let Some(a) = root.get_mut(list).and_then(Value::as_array_mut) {
            a.retain(|e| e != MESHOPT && e != QUANT);
            if a.is_empty() {
                root.remove(list);
            }
        }
    }
    Ok(Some(glb(
        &Value::Object(std::mem::take(root) as Map<String, Value>),
        &out,
    )))
}

/// A GLB of `json` and `bin`.
fn glb(json: &Value, bin: &[u8]) -> Vec<u8> {
    let mut j = serde_json::to_vec(json).expect("a JSON value serializes");
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let total = 12 + 8 + j.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(j.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&j);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(bin);
    out
}

type Imported = (
    gltf::Document,
    Vec<gltf::buffer::Data>,
    Vec<gltf::image::Data>,
);

/// `gltf::import` for a path, through [`normalize`] when the file requires what the `gltf` crate refuses.
///
/// The file is read through [`gizmo_core::vfs`], so a mounted one (a pack in the browser or an
/// APK) imports as one on disk does. A file that names buffers or images beside it is imported from
/// its folder by the `gltf` crate, which reads only the disk.
pub(crate) fn import(path: &str) -> Result<Imported, gltf::Error> {
    at_once(import_paced(path, &Pace::default()))
}

/// `gltf::import_slice`, through [`normalize`] when the bytes require what the `gltf` crate refuses.
pub(crate) fn import_slice(bytes: &[u8]) -> Result<Imported, gltf::Error> {
    at_once(import_slice_paced(bytes, &Pace::default()))
}

/// [`import`], stopping as `pace` says.
pub(crate) async fn import_paced(path: &str, pace: &Pace) -> Result<Imported, gltf::Error> {
    let bytes = gizmo_core::vfs::read(path).map_err(gltf::Error::Io)?;
    pace.rest().await;
    match plain(&bytes, Path::new(path).parent())? {
        Some(plain) => import_plain(&plain, pace).await,
        // (from the bytes read: `gltf::import(path)` went to the disk again, where a mounted
        // file is not, and every model in a phone's pack failed to load)
        None => match import_plain(&bytes, pace).await {
            Err(gltf::Error::ExternalReferenceInSliceImport) => gltf::import(path),
            imported => imported,
        },
    }
}

/// [`import_slice`], stopping as `pace` says.
pub(crate) async fn import_slice_paced(bytes: &[u8], pace: &Pace) -> Result<Imported, gltf::Error> {
    match plain(bytes, None)? {
        Some(plain) => import_plain(&plain, pace).await,
        None => import_plain(bytes, pace).await,
    }
}

fn plain(bytes: &[u8], base: Option<&Path>) -> Result<Option<Vec<u8>>, gltf::Error> {
    normalize(bytes, base).map_err(|e| gltf::Error::Io(std::io::Error::other(e.to_string())))
}

/// `gltf::import_slice`, an image at a time: decoding them is most of an import. In a browser the large ones are
/// the browser's to decode, a few of them at once, where `pace` lets the import wait for them.
async fn import_plain(bytes: &[u8], pace: &Pace) -> Result<Imported, gltf::Error> {
    pace.rest().await;
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice(bytes)?;
    pace.rest().await;
    let buffers = gltf::import_buffers(&document, None, blob)?;
    let mut images = Vec::with_capacity(document.images().len());
    #[cfg(target_arch = "wasm32")]
    let mut ahead = Ahead::new(&document, &buffers, pace);
    for image in document.images() {
        pace.rest().await;
        #[cfg(target_arch = "wasm32")]
        if let Some(image) = ahead.next().await {
            images.push(image);
            continue;
        }
        images.push(gltf::image::Data::from_source(
            image.source(),
            None,
            &buffers,
        )?);
    }
    #[cfg(target_arch = "wasm32")]
    drop(ahead);
    Ok((document, buffers, images))
}

/// The images of a file the browser decodes, started a few ahead of the one asked for.
#[cfg(target_arch = "wasm32")]
struct Ahead<'a> {
    waiting: std::iter::Map<gltf::iter::Images<'a>, Start<'a>>,
    started: std::collections::VecDeque<Option<crate::asset::web_image::Decoding>>,
    pace: &'a Pace,
}

#[cfg(target_arch = "wasm32")]
type Start<'a> =
    Box<dyn FnMut(gltf::Image<'a>) -> Option<crate::asset::web_image::Decoding> + Send + 'a>;

#[cfg(target_arch = "wasm32")]
impl<'a> Ahead<'a> {
    /// So many decoded and held at once.
    const AT_ONCE: usize = 4;

    fn new(
        document: &'a gltf::Document,
        buffers: &'a [gltf::buffer::Data],
        pace: &'a Pace,
    ) -> Self {
        let start = move |image: gltf::Image<'a>| {
            let gltf::image::Source::View { view, .. } = image.source() else {
                return None;
            };
            let end = view.offset().checked_add(view.length())?;
            let bytes = buffers
                .get(view.buffer().index())?
                .get(view.offset()..end)?;
            crate::asset::web_image::start(bytes)
        };
        Self {
            waiting: document.images().map(Box::new(start)),
            started: std::collections::VecDeque::new(),
            pace,
        }
    }

    /// The next image, or `None` where it is the engine's to decode.
    async fn next(&mut self) -> Option<gltf::image::Data> {
        if !self.pace.waits() {
            return None;
        }
        let more = Self::AT_ONCE - self.started.len().min(Self::AT_ONCE);
        self.started.extend(self.waiting.by_ref().take(more));
        let (pixels, width, height) = self.started.pop_front()??.rgba(self.pace).await?;
        Some(gltf::image::Data {
            pixels,
            format: gltf::image::Format::R8G8B8A8,
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// A GLB that exists only mounted — as in an APK's or the browser's pack, not on disk —
    /// imports from its path.
    #[test]
    fn a_mounted_glb_imports_from_its_path() {
        let positions: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        let doc = json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": positions.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": positions.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        });
        let path = "mounted-only/gltf_compat_test/triangle.glb";
        assert!(!std::path::Path::new(path).exists());
        gizmo_core::vfs::mount_file(path, super::glb(&doc, &positions));
        let (document, buffers, _) = super::import(path).expect("the mounted GLB imports");
        assert_eq!(document.meshes().count(), 1);
        assert_eq!(buffers[0].len(), positions.len());
    }
}
