use std::{
    fs, io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

fn collect_inputs(directory: &Path, inputs: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            collect_inputs(&entry.path(), inputs)?;
        } else if matches!(
            entry
                .path()
                .extension()
                .and_then(|extension| extension.to_str()),
            Some("rs" | "json")
        ) {
            inputs.push(entry.path());
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    // Keep the logical paths in the revision stable across source moves so an
    // existing release stays current when the extraction logic is identical.
    let mut inputs = [
        ("src/abc.rs", "src/avm2/abc.rs"),
        ("src/analysis.rs", "src/avm2/analysis.rs"),
        ("src/instructions.rs", "src/avm2/instructions.rs"),
        ("src/keys.rs", "src/keys/mod.rs"),
        ("src/service.rs", "src/server/service.rs"),
        ("src/swf.rs", "src/swf/tags.rs"),
        ("src/unpack.rs", "src/swf/unpack.rs"),
    ]
    .map(|(name, path)| (PathBuf::from(name), PathBuf::from(path)))
    .to_vec();
    println!("cargo:rerun-if-changed=src/keys");
    println!("cargo:rerun-if-changed=Cargo.lock");
    let mut rules = Vec::new();
    collect_inputs(Path::new("src/keys"), &mut rules)?;
    inputs.extend(
        rules
            .into_iter()
            .filter(|path| path != Path::new("src/keys/mod.rs"))
            .map(|path| (path.clone(), path)),
    );
    inputs.sort();
    let mut revision = Sha256::new();
    revision.update(b"tfm-parser-native-extraction-v1\0");
    for (name, path) in inputs {
        let source_path = path.to_string_lossy().replace('\\', "/");
        println!("cargo:rerun-if-changed={source_path}");
        let bytes = if path == Path::new("src/keys/mod.rs") {
            // Moving the entry module changed only the spelling of this include.
            fs::read_to_string(path)?
                .replace(
                    "include_str!(\"schema.json\")",
                    "include_str!(\"keys/schema.json\")",
                )
                .into_bytes()
        } else {
            fs::read(path)?
        };
        revision.update(name.to_string_lossy().replace('\\', "/").as_bytes());
        revision.update([0]);
        revision.update((bytes.len() as u64).to_le_bytes());
        revision.update(bytes);
    }
    revision.update(fs::read("Cargo.lock")?);
    println!(
        "cargo:rustc-env=TFM_PARSER_EXTRACTION_REVISION={:x}",
        revision.finalize()
    );
    Ok(())
}
