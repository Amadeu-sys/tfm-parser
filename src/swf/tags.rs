//! Read top-level SWF tags from an uncompressed or zlib-compressed file.

#![forbid(unsafe_code)]

use std::{borrow::Cow, ops::Range};

use flate2::{Decompress, FlushDecompress, Status};

pub(crate) const DEFAULT_LIMIT: u32 = 64 * 1024 * 1024;

pub struct Tags<'a> {
    pub body: Cow<'a, [u8]>,
    pub entries: Vec<(u16, Range<usize>)>,
}

pub fn read_tags(data: &[u8], limit: u32) -> Result<Tags<'_>, String> {
    let Some(header) = data.first_chunk::<9>() else {
        return Err("Truncated SWF header".into());
    };
    let [a, b, c, _, l0, l1, l2, l3, _] = *header;
    let length = u32::from_le_bytes([l0, l1, l2, l3]);
    if length < 9 || length > limit {
        return Err("SWF declared size exceeds limit or is invalid".into());
    }
    let body_size = (length - 8) as usize;
    let signature = [a, b, c];
    let body = match &signature {
        b"FWS" => Cow::Borrowed(&data[8..]),
        b"CWS" => Cow::Owned(decompress(&data[8..], body_size)?),
        _ => {
            return Err(format!(
                "Unsupported SWF signature {}; FWS/CWS required",
                bytes_repr(signature)
            ));
        }
    };
    if body.len() != body_size {
        return Err("SWF length mismatch".into());
    }

    let rect_bits = 5 + 4 * usize::from(body[0] >> 3);
    let mut position = 1;
    take(&body, &mut position, rect_bits.div_ceil(8) - 1 + 4)?;
    let mut entries = Vec::new();
    while position < body.len() {
        let header = u16::from_le_bytes(*take_array(&body, &mut position)?);
        let kind = header >> 6;
        let size = match header & 63 {
            63 => u32::from_le_bytes(*take_array(&body, &mut position)?) as usize,
            size => usize::from(size),
        };
        let start = position;
        take(&body, &mut position, size)?;
        if kind != 0 {
            entries.push((kind, start..position));
            continue;
        }
        if size != 0 {
            return Err("Invalid End tag".into());
        }
        if body[position..].iter().any(|&byte| byte != 0) {
            return Err("Nonzero data after End tag".into());
        }
        return Ok(Tags { body, entries });
    }
    Err("Missing SWF End tag".into())
}

fn decompress(input: &[u8], body_size: usize) -> Result<Vec<u8>, String> {
    let mut decoder = Decompress::new(true);
    let mut output = Vec::new();
    let mut chunk = [0; 16 * 1024];
    let limit = body_size + 1;
    let stream_error = "Truncated, oversized or trailing compressed SWF data";
    let mut consumed = 0;
    while output.len() < limit {
        let capacity = chunk.len().min(limit - output.len());
        let status = decoder
            .decompress(
                &input[consumed..],
                &mut chunk[..capacity],
                FlushDecompress::None,
            )
            .map_err(|_| "Invalid compressed SWF".to_owned())?;
        let next_input = decoder.total_in() as usize;
        let written = decoder.total_out() as usize - output.len();
        output.extend_from_slice(&chunk[..written]);
        if status == Status::StreamEnd {
            return if next_input == input.len() {
                Ok(output)
            } else {
                Err(stream_error.into())
            };
        }
        if next_input == consumed && written == 0 {
            break;
        }
        consumed = next_input;
    }
    Err(stream_error.into())
}

fn take<'a>(body: &'a [u8], position: &mut usize, size: usize) -> Result<&'a [u8], String> {
    if size > body.len() - *position {
        return Err(format!("Truncated data at byte {position}: need {size}"));
    }
    let start = *position;
    *position += size;
    Ok(&body[start..*position])
}

fn take_array<'a, const N: usize>(
    body: &'a [u8],
    position: &mut usize,
) -> Result<&'a [u8; N], String> {
    take(body, position, N)?
        .try_into()
        .map_err(|_| "Invalid SWF field width".into())
}

fn bytes_repr(signature: [u8; 3]) -> String {
    use std::fmt::Write;

    let quote = if signature.contains(&b'\'') && !signature.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut repr = format!("b{quote}");
    for byte in signature {
        match byte {
            b'\t' => repr.push_str("\\t"),
            b'\n' => repr.push_str("\\n"),
            b'\r' => repr.push_str("\\r"),
            b' '..=b'~' => {
                if byte == b'\\' || char::from(byte) == quote {
                    repr.push('\\');
                }
                repr.push(char::from(byte));
            }
            _ => {
                let _ = write!(repr, "\\x{byte:02x}");
            }
        }
    }
    repr.push(quote);
    repr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_ranges_into_the_uncompressed_body() -> Result<(), String> {
        let swf = b"FWS\x0a\x13\0\0\0\0\0\0\0\0\x42\0ab\0\0";
        let tags = read_tags(swf, DEFAULT_LIMIT)?;
        assert_eq!(tags.entries, [(1, 7..9)]);
        assert_eq!(&tags.body[7..9], b"ab");
        Ok(())
    }
}
