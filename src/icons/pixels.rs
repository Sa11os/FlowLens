//! Portable pixel conversion/encoding, independently exercised without Windows.
use base64::{Engine, engine::general_purpose::STANDARD};
pub(super) const SIZE: usize = 24;
pub(super) const PIXELS: usize = SIZE * SIZE * 4;

/// Draw on black and white. Recover transparency from the background
/// contribution, including legacy masked icons whose raw alpha is zero.
pub(super) fn rgba(black: &[u8], white: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(black.len());
    for (b, w) in black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0)
    {
        let diff = (0..3)
            .map(|i| w[i].saturating_sub(b[i]) as u16)
            .sum::<u16>()
            / 3;
        let alpha = 255u16 - diff;
        for i in [2, 1, 0] {
            let component = (u16::from(b[i]) * 255 + alpha / 2)
                .checked_div(alpha)
                .unwrap_or_default();
            out.push(component.min(255) as u8);
        }
        out.push(alpha as u8);
    }
    out
}

pub(super) fn encode(pixels: &[u8]) -> Option<String> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, SIZE as u32, SIZE as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().ok()?.write_image_data(pixels).ok()?;
    }
    (bytes.len() <= 4096).then(|| format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn black_white_preserve_alpha_and_rgb() {
        assert_eq!(rgba(&[0, 0, 0, 0], &[255, 255, 255, 0]), [0, 0, 0, 0]);
        assert_eq!(rgba(&[10, 20, 30, 0], &[10, 20, 30, 0]), [30, 20, 10, 255]);
        assert_eq!(rgba(&[0, 0, 128, 0], &[127, 127, 255, 0]), [255, 0, 0, 128]);
    }
    #[test]
    fn icon_format_is_bounded_png() {
        let result = encode(&vec![0; PIXELS]).unwrap();
        let decoded = STANDARD
            .decode(result.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        assert_eq!(&decoded[..8], b"\x89PNG\r\n\x1a\n");
        assert!(decoded.len() <= 4096);
    }
}
