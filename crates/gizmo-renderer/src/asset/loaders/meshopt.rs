//! Decoders for `EXT_meshopt_compression`: meshoptimizer's vertex buffer, index buffer and index
//! sequence codecs and its four vertex filters, in plain Rust.
//!
//! A port of the scalar paths of meshoptimizer 0.25 (`vertexcodec.cpp`, `indexcodec.cpp`,
//! `vertexfilter.cpp`; MIT licence, © Arseny Kapoulkine). The bitstreams are those of the extension's
//! specification; the decoders return exactly the bytes the reference decoder writes, which
//! `tests/meshopt_codec.rs` checks against data the reference library encoded and decoded.
//!
//! gltfpack and gltf-transform compress with these by default, and the `gltf` crate refuses a file
//! that requires the extension. `gltf_compat` decodes such a file into a plain one before import.

/// Why a stream did not decode. The reference decoder's error codes: −1 header or version, −2 a
/// truncated stream, −3 trailing bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// Not this codec's header, or a version newer than this decoder knows.
    Header,
    /// The stream ended before the data it describes.
    Truncated,
    /// The stream did not end where its data does.
    TrailingData,
    /// An argument the codec cannot take (a vertex size not a multiple of four, an index count
    /// not a multiple of three, an unknown filter or stride).
    Invalid,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DecodeError::Header => "not a meshopt stream of a known version",
            DecodeError::Truncated => "meshopt stream is truncated",
            DecodeError::TrailingData => "meshopt stream has trailing data",
            DecodeError::Invalid => "invalid meshopt decode arguments",
        })
    }
}

impl std::error::Error for DecodeError {}

// ── Vertex codec ─────────────────────────────────────────────────────────────

const VERTEX_HEADER: u8 = 0xa0;
const DECODE_VERTEX_VERSION: u8 = 1;
const VERTEX_BLOCK_SIZE_BYTES: usize = 8192;
const VERTEX_BLOCK_MAX_SIZE: usize = 256;
const BYTE_GROUP_SIZE: usize = 16;
const BYTE_GROUP_DECODE_LIMIT: usize = 24;
const TAIL_MIN_SIZE_V0: usize = 32;
const TAIL_MIN_SIZE_V1: usize = 24;
const BITS_V0: [u32; 4] = [0, 2, 4, 8];
const BITS_V1: [u32; 5] = [0, 1, 2, 4, 8];

fn vertex_block_size(vertex_size: usize) -> usize {
    let r = (VERTEX_BLOCK_SIZE_BYTES / vertex_size) & !(BYTE_GROUP_SIZE - 1);
    r.min(VERTEX_BLOCK_MAX_SIZE)
}

/// One group of 16 bytes at `bits` per byte, the escapes read from after the packed bits. Returns
/// where the group's data ends.
fn decode_bytes_group(data: &[u8], pos: usize, out: &mut [u8], bits: u32) -> usize {
    match bits {
        0 => {
            out[..BYTE_GROUP_SIZE].fill(0);
            pos
        }
        8 => {
            out[..BYTE_GROUP_SIZE].copy_from_slice(&data[pos..pos + BYTE_GROUP_SIZE]);
            pos + BYTE_GROUP_SIZE
        }
        1 | 2 | 4 => {
            let packed = (BYTE_GROUP_SIZE * bits as usize) / 8;
            let mut var = pos + packed;
            let per_byte = 8 / bits;
            let escape = ((1u32 << bits) - 1) as u8;
            let mut o = 0;
            for b in 0..packed {
                let mut byte = data[pos + b];
                if bits == 1 {
                    // 1-bit groups store their eight values in reverse bit order.
                    byte = byte.reverse_bits();
                }
                for _ in 0..per_byte {
                    let enc = byte >> (8 - bits);
                    byte = byte.wrapping_shl(bits);
                    if enc == escape {
                        out[o] = data[var];
                        var += 1;
                    } else {
                        out[o] = enc;
                    }
                    o += 1;
                }
            }
            var
        }
        _ => unreachable!("unexpected bit length"),
    }
}

fn decode_bytes(
    data: &[u8],
    mut pos: usize,
    end: usize,
    out: &mut [u8],
    bits: &[u32],
) -> Result<usize, DecodeError> {
    let size = out.len();
    debug_assert!(size.is_multiple_of(BYTE_GROUP_SIZE));
    let header_size = (size / BYTE_GROUP_SIZE).div_ceil(4);
    if end - pos < header_size {
        return Err(DecodeError::Truncated);
    }
    let header = pos;
    pos += header_size;
    for i in (0..size).step_by(BYTE_GROUP_SIZE) {
        if end - pos < BYTE_GROUP_DECODE_LIMIT {
            return Err(DecodeError::Truncated);
        }
        let ho = i / BYTE_GROUP_SIZE;
        let k = ((data[header + ho / 4] >> ((ho % 4) * 2)) & 3) as usize;
        pos = decode_bytes_group(data, pos, &mut out[i..i + BYTE_GROUP_SIZE], bits[k]);
    }
    Ok(pos)
}

/// The deltas of one four-byte channel of a block back into vertices: per byte (`width` 1), per
/// 16-bit lane (2), or 32-bit xor with a rotation (4, version 1).
fn decode_deltas(
    buffer: &[u8],
    transposed: &mut [u8],
    k: usize,
    vertex_count: usize,
    vertex_size: usize,
    last: &[u8],
    width: usize,
    xor_rot: Option<u32>,
) {
    let mut lane = 0;
    while lane < 4 {
        let src = &buffer[lane * vertex_count..];
        let mut p: u32 = 0;
        for j in 0..width {
            p |= (last[k + lane + j] as u32) << (8 * j);
        }
        let mut off = k + lane;
        for i in 0..vertex_count {
            let mut v: u32 = src[i] as u32;
            for j in 1..width {
                v |= (src[i + vertex_count * j] as u32) << (8 * j);
            }
            v = match xor_rot {
                Some(rot) => v.rotate_left(rot) ^ p,
                None => {
                    let mask = if width == 4 {
                        u32::MAX
                    } else {
                        (1u32 << (8 * width)) - 1
                    };
                    let un = (0u32.wrapping_sub(v & 1)) ^ (v >> 1);
                    un.wrapping_add(p) & mask
                }
            };
            for j in 0..width {
                transposed[off + j] = (v >> (8 * j)) as u8;
            }
            p = v;
            off += vertex_size;
        }
        lane += width;
    }
}

fn decode_vertex_block(
    data: &[u8],
    mut pos: usize,
    end: usize,
    out: &mut [u8],
    vertex_count: usize,
    vertex_size: usize,
    last: &mut [u8],
    channels: Option<&[u8]>,
    version: u8,
) -> Result<usize, DecodeError> {
    let mut buffer = [0u8; VERTEX_BLOCK_MAX_SIZE * 4];
    let mut transposed = vec![0u8; vertex_count * vertex_size];
    let aligned = (vertex_count + BYTE_GROUP_SIZE - 1) & !(BYTE_GROUP_SIZE - 1);
    let control_size = if version == 0 { 0 } else { vertex_size / 4 };
    if end - pos < control_size {
        return Err(DecodeError::Truncated);
    }
    let control = pos;
    pos += control_size;
    for k in (0..vertex_size).step_by(4) {
        let ctrl_byte = if version == 0 {
            0
        } else {
            data[control + k / 4]
        };
        for j in 0..4 {
            let ctrl = (ctrl_byte >> (j * 2)) & 3;
            let dst = &mut buffer[j * vertex_count..j * vertex_count + aligned];
            match ctrl {
                3 => {
                    if end - pos < vertex_count {
                        return Err(DecodeError::Truncated);
                    }
                    dst[..vertex_count].copy_from_slice(&data[pos..pos + vertex_count]);
                    pos += vertex_count;
                }
                2 => dst[..vertex_count].fill(0),
                _ => {
                    let bits: &[u32] = if version == 0 {
                        &BITS_V0
                    } else {
                        &BITS_V1[ctrl as usize..]
                    };
                    pos = decode_bytes(data, pos, end, dst, bits)?;
                }
            }
        }
        let channel = if version == 0 {
            0
        } else {
            channels.map_or(0, |c| c[k / 4])
        };
        match channel & 3 {
            0 => decode_deltas(
                &buffer,
                &mut transposed,
                k,
                vertex_count,
                vertex_size,
                last,
                1,
                None,
            ),
            1 => decode_deltas(
                &buffer,
                &mut transposed,
                k,
                vertex_count,
                vertex_size,
                last,
                2,
                None,
            ),
            2 => decode_deltas(
                &buffer,
                &mut transposed,
                k,
                vertex_count,
                vertex_size,
                last,
                4,
                Some((32 - (channel as u32 >> 4)) & 31),
            ),
            _ => return Err(DecodeError::Invalid),
        }
    }
    out[..vertex_count * vertex_size].copy_from_slice(&transposed);
    last[..vertex_size]
        .copy_from_slice(&transposed[vertex_size * (vertex_count - 1)..vertex_size * vertex_count]);
    Ok(pos)
}

/// `meshopt_decodeVertexBuffer`: `vertex_count` vertices of `vertex_size` bytes (a multiple of
/// four, at most 256).
pub fn decode_vertex_buffer(
    vertex_count: usize,
    vertex_size: usize,
    buffer: &[u8],
) -> Result<Vec<u8>, DecodeError> {
    if vertex_size == 0 || vertex_size > 256 || !vertex_size.is_multiple_of(4) {
        return Err(DecodeError::Invalid);
    }
    let mut out = vec![0u8; vertex_count * vertex_size];
    let end = buffer.len();
    if end < 1 {
        return Err(DecodeError::Truncated);
    }
    let header = buffer[0];
    if header & 0xf0 != VERTEX_HEADER {
        return Err(DecodeError::Header);
    }
    let version = header & 0x0f;
    if version > DECODE_VERTEX_VERSION {
        return Err(DecodeError::Header);
    }
    let mut pos = 1;
    let tail_size = vertex_size + if version == 0 { 0 } else { vertex_size / 4 };
    let tail_min = if version == 0 {
        TAIL_MIN_SIZE_V0
    } else {
        TAIL_MIN_SIZE_V1
    };
    let tail_pad = tail_size.max(tail_min);
    if end - pos < tail_pad {
        return Err(DecodeError::Truncated);
    }
    let tail = end - tail_size;
    let mut last = [0u8; 256];
    last[..vertex_size].copy_from_slice(&buffer[tail..tail + vertex_size]);
    let channels =
        (version != 0).then(|| &buffer[tail + vertex_size..tail + vertex_size + vertex_size / 4]);
    let block = vertex_block_size(vertex_size);
    let mut offset = 0;
    while offset < vertex_count {
        let size = block.min(vertex_count - offset);
        pos = decode_vertex_block(
            buffer,
            pos,
            end,
            &mut out[offset * vertex_size..],
            size,
            vertex_size,
            &mut last,
            channels,
            version,
        )?;
        offset += size;
    }
    if end - pos != tail_pad {
        return Err(DecodeError::TrailingData);
    }
    Ok(out)
}

// ── Index codecs ─────────────────────────────────────────────────────────────

const INDEX_HEADER: u8 = 0xe0;
const SEQUENCE_HEADER: u8 = 0xd0;
const DECODE_INDEX_VERSION: u8 = 1;

fn decode_vbyte(data: &[u8], pos: &mut usize) -> u32 {
    let lead = data[*pos];
    *pos += 1;
    if lead < 128 {
        return lead as u32;
    }
    let mut result = (lead & 127) as u32;
    let mut shift = 7;
    for _ in 0..4 {
        let group = data[*pos];
        *pos += 1;
        result |= ((group & 127) as u32) << shift;
        shift += 7;
        if group < 128 {
            break;
        }
    }
    result
}

fn decode_index(data: &[u8], pos: &mut usize, last: u32) -> u32 {
    let v = decode_vbyte(data, pos);
    let d = (v >> 1) ^ 0u32.wrapping_sub(v & 1);
    last.wrapping_add(d)
}

/// `meshopt_decodeIndexBuffer`: a triangle list of `index_count` indices.
pub fn decode_index_buffer(index_count: usize, buffer: &[u8]) -> Result<Vec<u32>, DecodeError> {
    if !index_count.is_multiple_of(3) {
        return Err(DecodeError::Invalid);
    }
    if buffer.len() < 1 + index_count / 3 + 16 {
        return Err(DecodeError::Truncated);
    }
    if buffer[0] & 0xf0 != INDEX_HEADER {
        return Err(DecodeError::Header);
    }
    let version = buffer[0] & 0x0f;
    if version > DECODE_INDEX_VERSION {
        return Err(DecodeError::Header);
    }
    let mut out = vec![0u32; index_count];
    let mut edge = [[u32::MAX; 2]; 16];
    let mut verts = [u32::MAX; 16];
    let (mut eo, mut vo) = (0usize, 0usize);
    let (mut next, mut last) = (0u32, 0u32);
    let fecmax = if version >= 1 { 13 } else { 15 };
    let mut code = 1usize;
    let mut data = code + index_count / 3;
    let safe_end = buffer.len() - 16;
    let codeaux = safe_end;
    let push_v = |verts: &mut [u32; 16], vo: &mut usize, v: u32, cond: bool| {
        verts[*vo] = v;
        *vo = (*vo + cond as usize) & 15;
    };
    let push_e = |edge: &mut [[u32; 2]; 16], eo: &mut usize, a: u32, b: u32| {
        edge[*eo] = [a, b];
        *eo = (*eo + 1) & 15;
    };
    let mut i = 0;
    while i < index_count {
        if data > safe_end {
            return Err(DecodeError::Truncated);
        }
        let codetri = buffer[code];
        code += 1;
        if codetri < 0xf0 {
            let fe = (codetri >> 4) as usize;
            let e = edge[(eo.wrapping_sub(1).wrapping_sub(fe)) & 15];
            let (a, b) = (e[0], e[1]);
            let fec = (codetri & 15) as i32;
            let c;
            if fec < fecmax {
                let cf = verts[(vo.wrapping_sub(1).wrapping_sub(fec as usize)) & 15];
                c = if fec == 0 { next } else { cf };
                let fec0 = fec == 0;
                next += fec0 as u32;
                push_v(&mut verts, &mut vo, c, fec0);
            } else {
                c = if fec != 15 {
                    last.wrapping_add((fec - (fec ^ 3)) as u32)
                } else {
                    decode_index(buffer, &mut data, last)
                };
                last = c;
                push_v(&mut verts, &mut vo, c, true);
            }
            push_e(&mut edge, &mut eo, c, b);
            push_e(&mut edge, &mut eo, a, c);
            out[i..i + 3].copy_from_slice(&[a, b, c]);
        } else if codetri < 0xfe {
            let aux = buffer[codeaux + (codetri & 15) as usize];
            let (feb, fec) = ((aux >> 4) as usize, (aux & 15) as usize);
            let a = next;
            next += 1;
            let bf = verts[vo.wrapping_sub(feb) & 15];
            let b = if feb == 0 { next } else { bf };
            next += (feb == 0) as u32;
            let cf = verts[vo.wrapping_sub(fec) & 15];
            let c = if fec == 0 { next } else { cf };
            next += (fec == 0) as u32;
            out[i..i + 3].copy_from_slice(&[a, b, c]);
            push_v(&mut verts, &mut vo, a, true);
            push_v(&mut verts, &mut vo, b, feb == 0);
            push_v(&mut verts, &mut vo, c, fec == 0);
            push_e(&mut edge, &mut eo, b, a);
            push_e(&mut edge, &mut eo, c, b);
            push_e(&mut edge, &mut eo, a, c);
        } else {
            let aux = buffer[data];
            data += 1;
            let fea = if codetri == 0xfe { 0 } else { 15 };
            let (feb, fec) = ((aux >> 4) as usize, (aux & 15) as usize);
            if aux == 0 {
                next = 0;
            }
            let mut a = if fea == 0 {
                next += 1;
                next - 1
            } else {
                0
            };
            let mut b = if feb == 0 {
                next += 1;
                next - 1
            } else {
                verts[vo.wrapping_sub(feb) & 15]
            };
            let mut c = if fec == 0 {
                next += 1;
                next - 1
            } else {
                verts[vo.wrapping_sub(fec) & 15]
            };
            if fea == 15 {
                a = decode_index(buffer, &mut data, last);
                last = a;
            }
            if feb == 15 {
                b = decode_index(buffer, &mut data, last);
                last = b;
            }
            if fec == 15 {
                c = decode_index(buffer, &mut data, last);
                last = c;
            }
            out[i..i + 3].copy_from_slice(&[a, b, c]);
            push_v(&mut verts, &mut vo, a, true);
            push_v(&mut verts, &mut vo, b, feb == 0 || feb == 15);
            push_v(&mut verts, &mut vo, c, fec == 0 || fec == 15);
            push_e(&mut edge, &mut eo, b, a);
            push_e(&mut edge, &mut eo, c, b);
            push_e(&mut edge, &mut eo, a, c);
        }
        i += 3;
    }
    if data != safe_end {
        return Err(DecodeError::TrailingData);
    }
    Ok(out)
}

/// `meshopt_decodeIndexSequence`: `index_count` indices of any topology.
pub fn decode_index_sequence(index_count: usize, buffer: &[u8]) -> Result<Vec<u32>, DecodeError> {
    if buffer.len() < 1 + index_count + 4 {
        return Err(DecodeError::Truncated);
    }
    if buffer[0] & 0xf0 != SEQUENCE_HEADER {
        return Err(DecodeError::Header);
    }
    if buffer[0] & 0x0f > DECODE_INDEX_VERSION {
        return Err(DecodeError::Header);
    }
    let mut pos = 1;
    let safe_end = buffer.len() - 4;
    let mut last = [0u32; 2];
    let mut out = vec![0u32; index_count];
    for o in out.iter_mut() {
        if pos >= safe_end {
            return Err(DecodeError::Truncated);
        }
        let mut v = decode_vbyte(buffer, &mut pos);
        let current = (v & 1) as usize;
        v >>= 1;
        let d = (v >> 1) ^ 0u32.wrapping_sub(v & 1);
        let index = last[current].wrapping_add(d);
        last[current] = index;
        *o = index;
    }
    if pos != safe_end {
        return Err(DecodeError::TrailingData);
    }
    Ok(out)
}

// ── Filters ──────────────────────────────────────────────────────────────────

/// A filter the extension names for an `ATTRIBUTES` stream, undone in place after decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Filter {
    /// Nothing to undo.
    None,
    /// Normals or tangents, octahedral; stride 4 (i8 lanes) or 8 (i16).
    Octahedral,
    /// Rotations, the smallest three of a unit quaternion; stride 8.
    Quaternion,
    /// Floats as a 24-bit mantissa and an 8-bit exponent; any stride that is a multiple of four.
    Exponential,
    /// YCoCg colours; stride 4 or 8 (`EXT_meshopt_compression`'s fourth filter, meshoptimizer 0.24).
    Color,
}

impl Filter {
    /// The filter the extension's `filter` property names; `None` for a name it does not define.
    pub fn from_name(name: &str) -> Option<Filter> {
        Some(match name {
            "NONE" => Filter::None,
            "OCTAHEDRAL" => Filter::Octahedral,
            "QUATERNION" => Filter::Quaternion,
            "EXPONENTIAL" => Filter::Exponential,
            "COLOR" => Filter::Color,
            _ => return None,
        })
    }
}

fn round_i(v: f32) -> i32 {
    (v + if v >= 0.0 { 0.5 } else { -0.5 }) as i32
}

fn oct<T: Copy>(
    data: &mut [u8],
    count: usize,
    read: impl Fn(&[u8], usize) -> i32,
    write: impl Fn(&mut [u8], usize, i32),
    size: usize,
    bits: u32,
) {
    let max = ((1i32 << (bits - 1)) - 1) as f32;
    for i in 0..count {
        let base = i * 4 * size;
        let mut x = read(data, base) as f32;
        let mut y = read(data, base + size) as f32;
        let z = read(data, base + 2 * size) as f32 - x.abs() - y.abs();
        let t = if z >= 0.0 { 0.0 } else { z };
        x += if x >= 0.0 { t } else { -t };
        y += if y >= 0.0 { t } else { -t };
        let l = (x * x + y * y + z * z).sqrt();
        let s = max / l;
        write(data, base, round_i(x * s));
        write(data, base + size, round_i(y * s));
        write(data, base + 2 * size, round_i(z * s));
    }
    let _ = std::marker::PhantomData::<T>;
}

/// Undoes `filter` on `count` decoded elements of `stride` bytes, in place (the reference
/// decoder's `meshopt_decodeFilter*`).
pub fn decode_filter(
    filter: Filter,
    data: &mut [u8],
    count: usize,
    stride: usize,
) -> Result<(), DecodeError> {
    match filter {
        Filter::None => Ok(()),
        Filter::Octahedral => {
            match stride {
                4 => oct::<i8>(
                    data,
                    count,
                    |d, o| d[o] as i8 as i32,
                    |d, o, v| d[o] = v as i8 as u8,
                    1,
                    8,
                ),
                8 => oct::<i16>(
                    data,
                    count,
                    |d, o| i16::from_le_bytes([d[o], d[o + 1]]) as i32,
                    |d, o, v| d[o..o + 2].copy_from_slice(&(v as i16).to_le_bytes()),
                    2,
                    16,
                ),
                _ => return Err(DecodeError::Invalid),
            }
            Ok(())
        }
        Filter::Quaternion => {
            if stride != 8 {
                return Err(DecodeError::Invalid);
            }
            let scale = 1.0 / 2f32.sqrt();
            for i in 0..count {
                let o = i * 8;
                let r =
                    |k: usize| i16::from_le_bytes([data[o + 2 * k], data[o + 2 * k + 1]]) as i32;
                let (c0, c1, c2, c3) = (r(0), r(1), r(2), r(3));
                let sf = c3 | 3;
                let ss = scale / sf as f32;
                let x = c0 as f32 * ss;
                let y = c1 as f32 * ss;
                let z = c2 as f32 * ss;
                let ww = 1.0 - x * x - y * y - z * z;
                let w = if ww >= 0.0 { ww } else { 0.0 }.sqrt();
                let xf = round_i(x * 32767.0);
                let yf = round_i(y * 32767.0);
                let zf = round_i(z * 32767.0);
                let wf = (w * 32767.0 + 0.5) as i32;
                let qc = (c3 & 3) as usize;
                let mut put = |k: usize, v: i32| {
                    data[o + 2 * k..o + 2 * k + 2].copy_from_slice(&(v as i16).to_le_bytes())
                };
                put((qc + 1) & 3, xf);
                put((qc + 2) & 3, yf);
                put((qc + 3) & 3, zf);
                put(qc & 3, wf);
            }
            Ok(())
        }
        Filter::Exponential => {
            if stride == 0 || !stride.is_multiple_of(4) {
                return Err(DecodeError::Invalid);
            }
            for i in 0..count * (stride / 4) {
                let o = i * 4;
                let v = u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
                let m = ((v << 8) as i32) >> 8;
                let e = (v as i32) >> 24;
                let scale = f32::from_bits(((e + 127) as u32) << 23);
                let f = scale * m as f32;
                data[o..o + 4].copy_from_slice(&f.to_bits().to_le_bytes());
            }
            Ok(())
        }
        Filter::Color => {
            let (size, bits) = match stride {
                4 => (1usize, 8u32),
                8 => (2, 16),
                _ => return Err(DecodeError::Invalid),
            };
            let max = ((1u32 << bits) - 1) as f32;
            let rd = |d: &[u8], o: usize| {
                if size == 1 {
                    d[o] as i32
                } else {
                    u16::from_le_bytes([d[o], d[o + 1]]) as i32
                }
            };
            let sx = |v: i32| {
                if size == 1 {
                    v as u8 as i8 as i32
                } else {
                    v as u16 as i16 as i32
                }
            };
            for i in 0..count {
                let o = i * 4 * size;
                let mut as_ = rd(data, o + 3 * size);
                as_ |= as_ >> 1;
                as_ |= as_ >> 2;
                as_ |= as_ >> 4;
                as_ |= as_ >> 8;
                let y = rd(data, o);
                let co = sx(rd(data, o + size));
                let cg = sx(rd(data, o + 2 * size));
                let r = y + co - cg;
                let g = y + cg;
                let b = y - co - cg;
                let mut a = rd(data, o + 3 * size);
                a = ((a << 1) & as_) | (a & 1);
                let ss = max / as_ as f32;
                let vals = [
                    (r as f32 * ss + 0.5) as i32,
                    (g as f32 * ss + 0.5) as i32,
                    (b as f32 * ss + 0.5) as i32,
                    (a as f32 * ss + 0.5) as i32,
                ];
                for (k, v) in vals.into_iter().enumerate() {
                    if size == 1 {
                        data[o + k] = v as u8;
                    } else {
                        data[o + 2 * k..o + 2 * k + 2].copy_from_slice(&(v as u16).to_le_bytes());
                    }
                }
            }
            Ok(())
        }
    }
}
