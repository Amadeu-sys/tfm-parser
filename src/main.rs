use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tfm_parser::{BlockReport, InspectionOptions, Swf};

#[derive(Parser)]
#[command(about = "Read and summarize a local SWF file", subcommand_negates_reqs = true, args_conflicts_with_subcommands = true)]
struct Args {
    /// SWF file to analyze.
    #[arg(required = true)]
    swf: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,

    /// Decode and index every method.
    #[arg(long)]
    all_code: bool,

    /// ABC index for method and symbol queries.
    #[arg(long, default_value_t = 0)]
    block: usize,

    /// Decode a method's instructions and basic blocks.
    #[arg(long)]
    method: Option<usize>,

    /// Find references to an exact qualified name.
    #[arg(long)]
    symbol: Option<String>,

    /// Write the JSON report to a file.
    #[arg(long)]
    output: Option<PathBuf>,

    /// Extract native keys and report their evidence and validation.
    #[arg(long)]
    keys: bool,

    /// Save the versioned native keys JSON. Implies --keys.
    #[arg(long)]
    keys_file: Option<PathBuf>,

    /// Reconstruct an SWF from a supported container and write it to a new file.
    #[arg(long, value_name = "OUTPUT_SWF", conflicts_with_all = ["output", "all_code", "block", "method", "symbol", "keys", "keys_file"])]
    unpack: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Extract a SWF and compare its keys with an existing reference offline.
    Compare {
        swf: PathBuf,
        reference: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Publish the current SWF and its extracted keys over HTTP.
    Serve(ServeArgs),
}

#[derive(clap::Args)]
struct ServeArgs {
    #[arg(long, default_value = "runtime")]
    runtime: PathBuf,
    #[arg(long, default_value = tfm_parser::service::SOURCE)]
    source_url: String,
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    #[arg(long, default_value_t = 8091)]
    port: u16,
    #[arg(long, default_value_t = 8.0)]
    interval: f64,
    #[arg(long)]
    seed_swf: Option<PathBuf>,
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    verbose: bool,
}

#[derive(Serialize)]
struct Report {
    source: String,
    sha256: String,
    structure_seconds: f64,
    blocks: Vec<BlockReport>,
    total_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    extraction: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_encoding: Option<&'static str>,
}

#[derive(Serialize)]
struct SavedReport {
    report: String,
    seconds: f64,
    complete: Vec<Option<bool>>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let result = match &args.command {
        Some(Command::Compare { swf, reference, output }) => compare(swf, reference, output),
        Some(Command::Serve(args)) => serve(args).map_err(Into::into),
        None => run(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve(args: &ServeArgs) -> Result<(), String> {
    let interval = Duration::try_from_secs_f64(args.interval).map_err(|_| "Invalid update interval")?;
    tfm_parser::server::serve(tfm_parser::server::ServeOptions {
        runtime: args.runtime.clone(), source_url: args.source_url.clone(), host: args.host.clone(), port: args.port,
        interval, seed_swf: args.seed_swf.clone(), offline: args.offline, verbose: args.verbose,
    }, axum::Router::new())
}

fn run(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let source = args.swf.as_deref().ok_or("Missing SWF path")?;
    let outputs = [args.output.as_deref(), args.keys_file.as_deref(), args.unpack.as_deref()];
    if outputs.into_iter().flatten().any(|output| same_path(source, output))
        || args.output.as_deref().zip(args.keys_file.as_deref()).is_some_and(|(left, right)| same_path(left, right)) {
        argument_error(
            ErrorKind::ArgumentConflict,
            "Input SWF, keys file and report must use different paths",
        );
    }
    let start = Instant::now();
    let raw = fs::read(source)
        .map_err(|error| format!("Cannot read {}: {error}", source.display()))?;
    if let Some(output) = &args.unpack {
        return unpack(&raw, output);
    }
    let swf = Swf::parse(&raw)?;
    let indexes = swf.indexes()?;
    let structure_seconds = seconds_since(start);
    let sha256 = format!("{:x}", Sha256::digest(&raw));
    let options = InspectionOptions {
        all_code: args.all_code,
        block: args.block,
        method: args.method,
        symbol: args.symbol.as_deref(),
    };
    let blocks = match tfm_parser::inspect_indexes(&indexes, &options) {
        Err(error)
            if matches!(
                error.as_str(),
                "Method ID does not exist" | "ABC block does not exist"
            ) =>
        {
            argument_error(ErrorKind::InvalidValue, &error);
        }
        result => result?,
    };
    let extraction = (args.keys || args.keys_file.is_some()).then(|| tfm_parser::keys::extract(&indexes));
    let key_encoding = extraction.as_ref().map(|_| "native AVM2 strings, escaped in JSON");
    let report = Report {
        source: display_path(source),
        sha256,
        structure_seconds,
        blocks,
        total_seconds: seconds_since(start),
        extraction,
        key_encoding,
    };
    if let Some((path, extraction)) = args.keys_file.as_deref().zip(report.extraction.as_ref()) {
        let keys = json!({"format": "abcnext.keys.v1", "source_sha256": report.sha256, "encoding": "native",
            "keys": extraction["keys"], "ambiguous": extraction["ambiguous"], "rule_errors": extraction["rule_errors"]});
        fs::write(path, serde_json::to_vec_pretty(&keys)?)?;
    }
    let rendered = serde_json::to_string_pretty(&report)?;
    let stdout = io::stdout();
    let mut stdout = stdout.lock();
    if let Some(output) = &args.output {
        fs::write(output, rendered)
            .map_err(|error| format!("Cannot write {}: {error}", output.display()))?;
        let saved = SavedReport {
            report: display_path(output),
            seconds: report.total_seconds,
            complete: report
                .blocks
                .iter()
                .map(|block| block.analysis.as_ref().map(|analysis| analysis.complete))
                .collect(),
        };
        writeln!(stdout, "{}", serde_json::to_string(&saved)?)?;
    } else {
        writeln!(stdout, "{rendered}")?;
    }
    Ok(())
}

fn compare(source: &Path, reference: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeSet;

    if same_path(output, source) || same_path(output, reference) {
        argument_error(ErrorKind::ArgumentConflict, "Output must differ from both inputs");
    }
    let start = Instant::now();
    let raw = fs::read(source)?;
    let swf = Swf::parse(&raw)?;
    let extracted = tfm_parser::keys::extract(&swf.indexes()?);
    let keys = extracted["keys"].as_object().ok_or("Invalid extracted keys")?;
    let saved: Value = serde_json::from_slice(&fs::read(reference)?)?;
    let saved = saved.get("keys").unwrap_or(&saved).as_object().ok_or("Reference must contain a key map")?;
    let expected: BTreeSet<_> = saved.keys().collect();
    let actual: BTreeSet<_> = keys.keys().collect();
    let differences: Vec<_> = actual.intersection(&expected).copied().filter(|name| normalize(&keys[*name]) != normalize(&saved[*name])).collect();
    let (configuration, symbols): (Vec<_>, Vec<_>) = expected.difference(&actual).copied().partition(|name| matches!(name.as_str(), "menu_title" | "menu_title_v1"));
    let report = json!({"source": display_path(source), "source_sha256": format!("{:x}", Sha256::digest(&raw)),
        "reference": display_path(reference), "extracted": keys.len(), "reference_count": saved.len(),
        "matching": expected.intersection(&actual).count() - differences.len(), "differences": differences,
        "remaining_symbol_names": symbols, "remaining_configuration_names": configuration,
        "extra_names": actual.difference(&expected).copied().collect::<Vec<_>>(), "ambiguous": extracted["ambiguous"],
        "rule_errors": extracted["rule_errors"], "reference_used_as_rule_input": false,
        "seconds": (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0});
    fs::write(output, serde_json::to_vec_pretty(&report)?)?;
    writeln!(io::stdout().lock(), "{}", serde_json::to_string(&report)?)?;
    Ok(())
}

fn normalize(value: &Value) -> Value {
    match value.as_str() {
        Some(text) if !text.is_empty() && text.bytes().all(|byte| (b'1'..=b'8').contains(&byte)) => {
            Value::String(text.bytes().map(|byte| char::from(byte - b'0')).collect())
        }
        _ => value.clone(),
    }
}

fn unpack(raw: &[u8], output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let swf = tfm_parser::unpack::unpack_swf(raw)?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("Cannot prepare {}: {error}", output.display()))?;
    file.write_all(&swf)
        .map_err(|error| format!("Cannot write {}: {error}", output.display()))?;
    file.persist_noclobber(output)
        .map_err(|error| format!("Cannot create {}: {error}", output.display()))?;
    writeln!(io::stdout().lock(), "{}", display_path(output))?;
    Ok(())
}

fn same_path(input: &Path, output: &Path) -> bool {
    input == output
        || same_file::is_same_file(input, output).unwrap_or(false)
        || fs::canonicalize(input)
            .ok()
            .zip(fs::canonicalize(output).ok())
            .is_some_and(|(input, output)| input == output)
}

fn argument_error(kind: ErrorKind, message: &str) -> ! {
    Args::command().error(kind, message).exit();
}

fn display_path(path: &Path) -> String {
    let normalized: PathBuf = path
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect();
    normalized.to_string_lossy().into_owned()
}

fn seconds_since(start: Instant) -> f64 {
    let micros = (start.elapsed().as_secs_f64() * 1_000_000.0).round();
    micros / 1_000_000.0
}
