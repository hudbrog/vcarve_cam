//! Lossless native transport for large artwork previews and passive plot scenes.
use super::MAX_WORKER_BYTES;
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use std::io::{Read, Write};

const MAGIC: &[u8; 8] = b"CAMGZIP1";
// A dense preview contains the editable artwork readings and a separate GPU
// vertex stream. Bound both the mailbox file and its expanded representation.
const MAX_PREVIEW_BYTES: usize = 4 * MAX_WORKER_BYTES;

pub(super) fn encode(metadata: &[u8], payload: &[u8]) -> Result<Vec<u8>, String> {
    let len = 4 + metadata.len() + payload.len();
    if len > MAX_PREVIEW_BYTES {
        return Err("Scene exceeds 512 MB before compression".into());
    }
    let mut header = MAGIC.to_vec();
    header.extend_from_slice(&(len as u32).to_le_bytes());
    let mut encoder = GzEncoder::new(header, Compression::fast());
    for chunk in [
        &(metadata.len() as u32).to_le_bytes()[..],
        metadata,
        payload,
    ] {
        encoder.write_all(chunk).map_err(|e| e.to_string())?;
    }
    let bytes = encoder.finish().map_err(|e| e.to_string())?;
    if bytes.len() > MAX_WORKER_BYTES {
        return Err("Compressed artwork preview exceeds the 128 MB worker limit".into());
    }
    Ok(bytes)
}

pub(super) fn decode(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let Some(body) = bytes.strip_prefix(MAGIC) else {
        return Ok(bytes);
    };
    let (len, compressed) = body
        .split_at_checked(4)
        .ok_or("Incomplete artwork preview header")?;
    let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
    if bytes.len() > MAX_WORKER_BYTES || len > MAX_PREVIEW_BYTES {
        return Err("Artwork preview exceeds the worker size limits".into());
    }
    let mut decoder = GzDecoder::new(compressed);
    let mut frame = vec![0; len];
    decoder.read_exact(&mut frame).map_err(|e| e.to_string())?;
    if decoder.read(&mut [0]).map_err(|e| e.to_string())? != 0 || !decoder.into_inner().is_empty() {
        return Err("Artwork preview length does not match its header".into());
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_preview_restores_exact_frame_and_rejects_damage() {
        let meta = br#"{"Ok":{"name":"Boat"}}"#;
        let payload = vec![0xa5; 4096];
        let bytes = encode(meta, &payload).unwrap();
        assert_eq!(
            decode(bytes.clone()).unwrap(),
            crate::pages::frame_message(meta, &payload)
        );
        let mut wrong_len = bytes.clone();
        wrong_len[8..12].copy_from_slice(&16u32.to_le_bytes());
        assert!(decode(wrong_len).is_err());
        let mut oversized = bytes.clone();
        oversized[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(oversized).is_err());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode(trailing).is_err());
        let mut damaged = bytes;
        damaged.pop();
        assert!(decode(damaged).is_err());
    }
}
