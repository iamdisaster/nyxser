//! QR codes for sharing a PeerId.

use qrcodegen::{QrCode, QrCodeEcc};
use serde::Serialize;

/// A QR code for the page to draw: a square of `size` units without the quiet
/// zone, and the dark parts as an SVG path.
#[derive(Debug, Serialize)]
pub struct QrView {
    pub size: i32,
    pub path: String,
}

pub fn encode(text: &str) -> Result<QrView, String> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium)
        .map_err(|_| "text is too long for a QR code".to_string())?;
    let size = code.size();
    let mut path = String::new();
    for y in 0..size {
        let mut x = 0;
        while x < size {
            let start = x;
            while x < size && code.get_module(x, y) {
                x += 1;
            }
            if x > start {
                let width = x - start;
                path.push_str(&format!("M{start} {y}h{width}v1h-{width}z"));
            } else {
                x += 1;
            }
        }
    }
    Ok(QrView { size, path })
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn a_peer_link_becomes_a_small_code() {
        let code = encode(&format!("nyxser://chat/{}", "ab".repeat(32))).unwrap();
        assert!(code.size <= 41, "{} units are hard to scan", code.size);
        // Three corners start with a dark line of 7 units, the fourth does not.
        let far = code.size - 7;
        assert!(code.path.starts_with("M0 0h7v1h-7z"));
        assert!(code.path.contains(&format!("M{far} 0h7v1h-7z")));
        assert!(code.path.contains(&format!("M0 {far}h7v1h-7z")));
        assert!(!code.path.contains(&format!("M{far} {far}h7v1h-7z")));
    }

    #[test]
    fn text_that_does_not_fit_is_an_error() {
        assert!(encode(&"a".repeat(5_000)).is_err());
    }
}
