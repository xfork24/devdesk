//! Whether an uploaded picture is complete. The first bytes only say what a file claims to be; a
//! truncated or altered picture has to be refused at the upload, before anything refers to it.
use std::io::{BufReader, ErrorKind, Read, Result};

/// Reads a whole PNG: every chunk is complete and matches its checksum, the picture has a size
/// and data, and the file closes with its end chunk.
pub(super) fn png(source: &mut dyn Read) -> Result<bool> {
    intact(png_chunks(&mut BufReader::with_capacity(64 * 1024, source)))
}

/// Reads a whole JPEG: complete segments, a frame with a size, picture data and the end marker.
pub(super) fn jpeg(source: &mut dyn Read) -> Result<bool> {
    intact(jpeg_segments(&mut BufReader::with_capacity(
        64 * 1024,
        source,
    )))
}

/// A file that stops too early is a damaged picture, not a storage fault.
fn intact(read: Result<bool>) -> Result<bool> {
    match read {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        other => other,
    }
}

fn array<const N: usize>(source: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    source.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn png_chunks(source: &mut impl Read) -> Result<bool> {
    if array(source)? != *b"\x89PNG\r\n\x1a\n" {
        return Ok(false);
    }
    let (mut first, mut data) = (true, false);
    loop {
        let length = u32::from_be_bytes(array(source)?);
        let kind: [u8; 4] = array(source)?;
        let header = &kind == b"IHDR";
        if header != first || (header && length != 13) || length > i32::MAX as u32 {
            return Ok(false);
        }
        let mut sum = crc32fast::Hasher::new();
        sum.update(&kind);
        if header {
            let body: [u8; 13] = array(source)?;
            if body[..4] == [0; 4] || body[4..8] == [0; 4] {
                return Ok(false);
            }
            sum.update(&body);
        } else {
            checksum(source, length, &mut sum)?;
        }
        if u32::from_be_bytes(array(source)?) != sum.finalize() {
            return Ok(false);
        }
        first = false;
        data |= &kind == b"IDAT" && length > 0;
        if &kind == b"IEND" {
            return Ok(data);
        }
    }
}

fn checksum(source: &mut impl Read, length: u32, sum: &mut crc32fast::Hasher) -> Result<()> {
    let mut buffer = [0; 8 * 1024];
    let mut left = length as usize;
    while left > 0 {
        let part = left.min(buffer.len());
        source.read_exact(&mut buffer[..part])?;
        sum.update(&buffer[..part]);
        left -= part;
    }
    Ok(())
}

fn jpeg_segments(source: &mut impl Read) -> Result<bool> {
    if array(source)? != [0xff, 0xd8] {
        return Ok(false);
    }
    let (mut frame, mut scan) = (false, false);
    let mut marker = next_marker(source, false)?;
    loop {
        match marker {
            None => return Ok(false),
            Some(0xd9) => return Ok(frame && scan),
            Some(0x01 | 0xd0..=0xd7) => marker = next_marker(source, scan)?,
            Some(kind) => {
                let length = u16::from_be_bytes(array(source)?);
                if length < 2 {
                    return Ok(false);
                }
                let mut body = vec![0; usize::from(length) - 2];
                source.read_exact(&mut body)?;
                // Every start-of-frame marker; C4, C8 and CC carry tables instead.
                if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
                    // The height may be left to a later segment, the width may not.
                    frame = body.len() >= 6 && body[3..5] != [0; 2];
                    if !frame {
                        return Ok(false);
                    }
                }
                let picture = kind == 0xda;
                scan |= picture;
                marker = next_marker(source, picture)?;
            }
        }
    }
}

/// The next marker. Only after a scan header may picture data stand in front of it.
fn next_marker(source: &mut impl Read, picture: bool) -> Result<Option<u8>> {
    loop {
        let [mut byte] = array(source)?;
        if byte != 0xff {
            if picture {
                continue;
            }
            return Ok(None);
        }
        while byte == 0xff {
            [byte] = array(source)?;
        }
        // FF00 is an escaped data byte, FFD0 to FFD7 separate parts of the same scan.
        if picture && matches!(byte, 0x00 | 0xd0..=0xd7) {
            continue;
        }
        return Ok((byte != 0).then_some(byte));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut sum = crc32fast::Hasher::new();
        sum.update(kind);
        sum.update(body);
        [
            &(body.len() as u32).to_be_bytes()[..],
            kind,
            body,
            &sum.finalize().to_be_bytes(),
        ]
        .concat()
    }

    fn sample_png() -> Vec<u8> {
        let header = [0, 0, 0, 2, 0, 0, 0, 2, 8, 0, 0, 0, 0];
        [
            b"\x89PNG\r\n\x1a\n".to_vec(),
            chunk(b"IHDR", &header),
            chunk(b"tEXt", b"note\0any"),
            chunk(b"IDAT", &[7; 20_000]),
            chunk(b"IEND", b""),
        ]
        .concat()
    }

    fn sample_jpeg() -> Vec<u8> {
        [
            &[0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2][..],
            &[0xff, 0xc2, 0, 8, 8, 0, 2, 0, 2, 1],
            &[0xff, 0xda, 0, 3, 1, 9, 0xff, 0x00, 9, 0xff, 0xd0, 9],
            // A progressive picture has tables and another scan after the first.
            &[0xff, 0xc4, 0, 3, 5, 0xff, 0xda, 0, 3, 1, 8, 8],
            &[0xff, 0xff, 0xd9],
        ]
        .concat()
    }

    #[test]
    fn a_complete_picture_passes_and_every_truncation_fails() {
        let (png_file, jpeg_file) = (sample_png(), sample_jpeg());
        assert!(png(&mut &png_file[..]).unwrap());
        assert!(jpeg(&mut &jpeg_file[..]).unwrap());
        for end in (0..200).chain([png_file.len() - 13, png_file.len() - 1]) {
            assert!(!png(&mut &png_file[..end]).unwrap(), "PNG 截断到 {end}");
        }
        for end in 0..jpeg_file.len() {
            assert!(!jpeg(&mut &jpeg_file[..end]).unwrap(), "JPEG 截断到 {end}");
        }
    }

    #[test]
    fn altered_bytes_and_empty_pictures_fail() {
        let mut altered = sample_png();
        altered[10_000] ^= 1;
        assert!(!png(&mut &altered[..]).unwrap());
        let header = [0, 0, 0, 0, 0, 0, 0, 2, 8, 0, 0, 0, 0];
        let empty = [
            b"\x89PNG\r\n\x1a\n".to_vec(),
            chunk(b"IHDR", &header),
            chunk(b"IDAT", &[1]),
            chunk(b"IEND", b""),
        ]
        .concat();
        assert!(!png(&mut &empty[..]).unwrap());
        // Only markers, no picture.
        assert!(!jpeg(&mut &[0xff, 0xd8, 0xff, 0xd9][..]).unwrap());
    }
}
