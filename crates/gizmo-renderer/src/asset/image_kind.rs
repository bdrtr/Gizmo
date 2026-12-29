//! Which images the browser is to decode (`super::web_image`). Apart from it so that it is tested where there is
//! no browser.

/// The kind of an encoded image, by its first bytes, if the browser is to decode it: a PNG or a JPEG large enough
/// for a frame to notice, that both decoders read alike. Not a PNG of 16 bits, which is brought down to 8 each in
/// its own way, nor a grey one with alpha.
pub(crate) fn takes(bytes: &[u8]) -> Option<&'static str> {
    /// Of a PNG, whose size is in its head: 512².
    const PIXELS: u64 = 512 * 512;
    /// Of a JPEG file, whose size takes finding.
    const BYTES: usize = 48 << 10;
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return (bytes.len() >= BYTES).then_some("image/jpeg");
    }
    let head = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .filter(|rest| rest.get(4..8) == Some(b"IHDR"))?;
    let side = |at: usize| {
        Some(u64::from(u32::from_be_bytes(
            *head.get(at..)?.first_chunk()?,
        )))
    };
    let (depth, colour) = (*head.get(16)?, *head.get(17)?);
    let alike = match colour {
        // Grey: with a transparent shade it is grey with alpha.
        0 => depth <= 8 && !has_transparent_shade(head),
        2 | 3 | 6 => depth <= 8,
        _ => false,
    };
    (alike && side(8)?.saturating_mul(side(12)?) >= PIXELS).then_some("image/png")
}

/// Whether a PNG has a `tRNS` chunk, which comes ahead of its pixels.
fn has_transparent_shade(mut chunks: &[u8]) -> bool {
    while let Some((length, rest)) = chunks.split_first_chunk::<4>() {
        match rest.get(..4) {
            Some(b"tRNS") => return true,
            Some(b"IDAT") | None => return false,
            Some(_) => {}
        }
        // (its kind, its data and its checksum)
        let next = (u32::from_be_bytes(*length) as usize).saturating_add(8);
        chunks = rest.get(next..).unwrap_or_default();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder};

    fn png(side: u32, colour: ExtendedColorType) -> Vec<u8> {
        let mut out = Vec::new();
        let pixels = vec![0; (side * side) as usize * usize::from(colour.bits_per_pixel()) / 8];
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(&pixels, side, side, colour)
            .unwrap();
        out
    }

    /// The large PNGs both decoders read alike are the browser's; a small one, one of 16 bits and a grey one
    /// with alpha, whichever way it has it, are not, nor is a file cut short or another kind.
    #[test]
    fn the_browser_is_given_what_it_reads_alike() {
        use ExtendedColorType::{La8, Rgb16, Rgb8, Rgba8, L16, L8};
        for colour in [Rgb8, Rgba8, L8] {
            assert_eq!(takes(&png(512, colour)), Some("image/png"), "{colour:?}");
            assert_eq!(takes(&png(511, colour)), None, "{colour:?}");
        }
        for colour in [La8, L16, Rgb16] {
            assert_eq!(takes(&png(512, colour)), None, "{colour:?}");
        }
        let grey = png(512, L8);
        let mut shade = grey.clone();
        // (after the head: its length, `IHDR`, 13 bytes and a checksum)
        shade.splice(33..33, *b"\0\0\0\x02tRNS\0\x07\0\0\0\0");
        assert_eq!(takes(&shade), None);
        for cut in 0..34 {
            let _ = takes(&grey[..cut]);
        }
        assert_eq!(takes(&grey[..20]), None);
        assert_eq!(takes(&[&[0xff, 0xd8, 0xff][..], &[0; 100]].concat()), None);
        let jpeg = [&[0xff, 0xd8, 0xff][..], &[0; 60_000]].concat();
        assert_eq!(takes(&jpeg), Some("image/jpeg"));
        assert_eq!(takes(&[b'R'; 100_000]), None);
    }
}
