//! What certificates are written in.

/// What a value of this kind holds in DER, and what stands behind it.
pub fn der(kind: u8, der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&[is, length], rest) = der.split_first_chunk()?;
    if is != kind {
        return None;
    }
    let (length, rest) = if length < 0x80 {
        (usize::from(length), rest)
    } else {
        // So many bytes that say it.
        let (bytes, rest) = rest.split_at_checked(usize::from(length & 0x7f))?;
        if bytes.len() > 4 {
            return None;
        }
        let length = bytes
            .iter()
            .fold(0_usize, |sum, byte| (sum << 8) | usize::from(*byte));
        (length, rest)
    };
    rest.split_at_checked(length)
}
