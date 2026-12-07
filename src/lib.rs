#![forbid(unsafe_code)]

pub mod avm2;
pub mod keys;
pub mod server;
pub mod swf;

use serde::Serialize;

pub use avm2::{abc, analysis, instructions};
pub use server::service;
pub use swf::{Swf, unpack};

/// Returns the structural summary of each DoABC or DoABC2 tag in a SWF.
pub fn summarize_swf(data: &[u8]) -> Result<Vec<abc::Summary>, String> {
    Ok(Swf::parse(data)?
        .indexes()?
        .iter()
        .map(abc::AbcIndex::summary)
        .collect())
}

#[derive(Default)]
pub struct InspectionOptions<'a> {
    pub all_code: bool,
    pub block: usize,
    pub method: Option<usize>,
    pub symbol: Option<&'a str>,
}

#[derive(Serialize)]
pub struct BlockReport {
    #[serde(flatten)]
    pub summary: abc::Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis: Option<analysis::AnalysisSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<MethodReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<analysis::Reference>>,
}

#[derive(Serialize)]
pub struct MethodReport {
    id: usize,
    signature: abc::Method,
    instructions: Vec<instructions::Instruction>,
    blocks: Vec<analysis::BasicBlock>,
}

pub fn inspect_swf(
    data: &[u8],
    options: &InspectionOptions<'_>,
) -> Result<Vec<BlockReport>, String> {
    inspect_indexes(&Swf::parse(data)?.indexes()?, options)
}

pub fn inspect_indexes(
    indexes: &[abc::AbcIndex<'_>],
    options: &InspectionOptions<'_>,
) -> Result<Vec<BlockReport>, String> {
    if (options.symbol.is_some() || options.method.is_some()) && options.block >= indexes.len() {
        return Err("ABC block does not exist".into());
    }
    let mut blocks = Vec::with_capacity(indexes.len());
    for (number, index) in indexes.iter().enumerate() {
        let selected = options.block == number;
        let symbol = options.symbol.filter(|_| selected);
        let scan = if options.all_code || symbol.is_some() {
            Some(analysis::scan_all(index, symbol)?)
        } else {
            None
        };
        let method = if let Some(id) = options.method.filter(|_| selected) {
            let Some(signature) = index.methods.get(id) else {
                return Err("Method ID does not exist".into());
            };
            let (instructions, blocks) = analysis::method_code(index, id)?;
            Some(MethodReport {
                id,
                signature: signature.clone(),
                instructions,
                blocks,
            })
        } else {
            None
        };
        let (analysis, references) = match scan {
            Some(scan) => (Some(scan.summary), symbol.map(|_| scan.references)),
            None => (None, None),
        };
        blocks.push(BlockReport {
            summary: index.summary(),
            analysis,
            method,
            symbol: symbol.map(str::to_owned),
            references,
        });
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    #[test]
    fn summarizes_both_abc_tag_types_in_plain_and_compressed_swfs()
    -> Result<(), Box<dyn std::error::Error>> {
        let abc = [16, 0, 46, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut body = vec![0; 5];
        body.extend((72u16 << 6 | abc.len() as u16).to_le_bytes());
        body.extend(abc);
        let name = b"named\0";
        body.extend((82u16 << 6 | (4 + name.len() + abc.len()) as u16).to_le_bytes());
        body.extend([0; 4]);
        body.extend(name);
        body.extend(abc);
        body.extend([0, 0]);
        let filesize = (8 + body.len()) as u32;
        let mut fws = b"FWS\x0a".to_vec();
        fws.extend(filesize.to_le_bytes());
        fws.extend(&body);
        let mut cws = b"CWS\x0a".to_vec();
        cws.extend(filesize.to_le_bytes());
        let mut encoder = ZlibEncoder::new(cws, Compression::default());
        encoder.write_all(&body)?;
        let cws = encoder.finish()?;
        let expected = summarize_swf(&fws)?;
        assert_eq!(expected.len(), 2);
        assert_eq!(expected[0].label.0, b"");
        assert_eq!(expected[1].label.0, b"named");
        assert_eq!(summarize_swf(&cws)?, expected);
        Ok(())
    }
}
