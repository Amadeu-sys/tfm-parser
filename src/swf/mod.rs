//! SWF tags, embedded ABC blocks, and container reconstruction.

mod tags;
pub mod unpack;

pub use tags::{Tags, read_tags};

use crate::abc::AbcIndex;

pub struct Swf<'a>(Tags<'a>);

impl<'a> Swf<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        Ok(Self(read_tags(data, tags::DEFAULT_LIMIT)?))
    }

    pub(crate) fn tags(&self) -> &Tags<'_> {
        &self.0
    }

    pub fn indexes(&self) -> Result<Vec<AbcIndex<'_>>, String> {
        let mut indexes = Vec::new();
        for (kind, range) in &self.0.entries {
            let payload = &self.0.body[range.clone()];
            match kind {
                72 => indexes.push(AbcIndex::parse(payload, b"")?),
                82 => {
                    let Some(named_block) = payload.get(4..) else {
                        return Err("Truncated data at byte 0: need 4".into());
                    };
                    let Some(label_end) = named_block.iter().position(|&byte| byte == 0) else {
                        return Err(format!("Truncated byte at {}", payload.len()));
                    };
                    indexes.push(AbcIndex::parse(
                        &named_block[label_end + 1..],
                        &named_block[..label_end],
                    )?);
                }
                _ => continue,
            }
        }
        Ok(indexes)
    }
}
