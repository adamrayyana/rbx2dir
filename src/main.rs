use std::env;
use std::fs;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::{Instance, WeakDom};
use serde_json::json;

#[derive(Debug, Clone, Copy)]
enum InputFormat {
    Binary,
    Xml,
}

#[derive(Debug)]
struct Cli {
    input: PathBuf,
    output: PathBuf,
    force: bool,
}

#[derive(Debug, Default)]
struct Stats {
    instances_written: usize,
    scripts_written: usize,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = parse_cli()?;

    let format = detect_format(&cli.input)?;
    let dom = load_dom(&cli.input, format)?;

    prepare_output_dir(&cli.output, cli.force)?;

    let mut stats = Stats::default();
    write_instance_recursive(&dom, dom.root_ref(), &cli.output, 0, &mut stats)?;

    println!("input: {}", cli.input.display());
    println!("format: {}", format_name(format));
    println!("output: {}", cli.output.display());
    println!("instances: {}", stats.instances_written);
    println!("scripts: {}", stats.scripts_written);

    Ok(())
}

fn parse_cli() -> Result<Cli> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut force = false;

    for arg in env::args().skip(1) {
        if arg == "-h" || arg == "--help" {
            print_help();
            std::process::exit(0);
        }

        if arg == "--force" {
            force = true;
            continue;
        }

        if input.is_none() {
            input = Some(PathBuf::from(arg));
            continue;
        }

        if output.is_none() {
            output = Some(PathBuf::from(arg));
            continue;
        }

        bail!("unexpected argument: {arg}");
    }

    let input = input.context("missing input file path")?;
    if !input.exists() {
        bail!("input file does not exist: {}", input.display());
    }

    let output = match output {
        Some(path) => path,
        None => default_output_path(&input),
    };

    Ok(Cli {
        input,
        output,
        force,
    })
}

fn print_help() {
    println!("rbx2dir - convert .rbxl/.rbxlx into directory tree");
    println!();
    println!("Usage:");
    println!("  rbx2dir <input.rbxl|input.rbxlx> [output_dir] [--force]");
    println!();
    println!("Examples:");
    println!("  rbx2dir place.rbxlx");
    println!("  rbx2dir place.rbxl extracted_place --force");
}

fn default_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("extracted_place");

    PathBuf::from(format!("{stem}_extracted"))
}

fn format_name(format: InputFormat) -> &'static str {
    match format {
        InputFormat::Binary => "rbxl (binary)",
        InputFormat::Xml => "rbxlx (xml)",
    }
}

fn detect_format(input: &Path) -> Result<InputFormat> {
    let mut header = [0_u8; 8];
    let mut file =
        File::open(input).with_context(|| format!("failed to open {}", input.display()))?;
    let bytes_read = file
        .read(&mut header)
        .with_context(|| format!("failed to read header from {}", input.display()))?;
    let header = &header[..bytes_read];

    if header.starts_with(b"<roblox!") {
        return Ok(InputFormat::Binary);
    }
    if header.starts_with(b"<roblox") {
        return Ok(InputFormat::Xml);
    }

    if let Some(ext) = input.extension().and_then(|v| v.to_str()) {
        if ext.eq_ignore_ascii_case("rbxl") {
            return Ok(InputFormat::Binary);
        }
        if ext.eq_ignore_ascii_case("rbxlx") {
            return Ok(InputFormat::Xml);
        }
    }

    bail!(
        "could not determine file format for {} (expected .rbxl or .rbxlx)",
        input.display()
    )
}

fn load_dom(input: &Path, format: InputFormat) -> Result<WeakDom> {
    let file = File::open(input).with_context(|| format!("failed to open {}", input.display()))?;
    let reader = BufReader::new(file);

    match format {
        InputFormat::Binary => rbx_binary::from_reader(reader)
            .with_context(|| format!("failed to parse {} as binary rbxl", input.display())),
        InputFormat::Xml => rbx_xml::from_reader_default(reader)
            .with_context(|| format!("failed to parse {} as xml rbxlx", input.display())),
    }
}

fn prepare_output_dir(output: &Path, force: bool) -> Result<()> {
    if output.exists() {
        if force {
            if output.is_dir() {
                fs::remove_dir_all(output)
                    .with_context(|| format!("failed to remove {}", output.display()))?;
            } else {
                fs::remove_file(output)
                    .with_context(|| format!("failed to remove {}", output.display()))?;
            }
            fs::create_dir_all(output)
                .with_context(|| format!("failed to create {}", output.display()))?;
            return Ok(());
        }

        if output.is_file() {
            bail!(
                "output path is a file: {} (pass a directory path or use --force)",
                output.display()
            );
        }

        let is_empty = fs::read_dir(output)
            .with_context(|| format!("failed to read {}", output.display()))?
            .next()
            .is_none();

        if !is_empty {
            bail!(
                "output directory is not empty: {} (use --force to replace it)",
                output.display()
            );
        }

        return Ok(());
    }

    fs::create_dir_all(output).with_context(|| format!("failed to create {}", output.display()))
}

fn write_instance_recursive(
    dom: &WeakDom,
    referent: Ref,
    parent_dir: &Path,
    sibling_index: usize,
    stats: &mut Stats,
) -> Result<()> {
    let instance = dom
        .get_by_ref(referent)
        .with_context(|| format!("missing instance for referent {referent}"))?;

    let instance_dir = parent_dir.join(instance_dir_name(instance, sibling_index));
    fs::create_dir_all(&instance_dir)
        .with_context(|| format!("failed to create {}", instance_dir.display()))?;

    write_instance_meta(&instance_dir, instance, referent, stats)?;
    stats.instances_written += 1;

    for (child_index, child_ref) in instance.children().iter().copied().enumerate() {
        write_instance_recursive(dom, child_ref, &instance_dir, child_index, stats)?;
    }

    Ok(())
}

fn instance_dir_name(instance: &Instance, sibling_index: usize) -> String {
    let class = sanitize_segment(&instance.class.to_string());
    let name = sanitize_segment(&instance.name);
    format!("{sibling_index:04}_{name}__{class}")
}

fn sanitize_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut prev_underscore = false;

    for ch in value.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            prev_underscore = false;
            Some(ch)
        } else if matches!(ch, ' ' | '_' | '-' | '.') {
            if prev_underscore {
                None
            } else {
                prev_underscore = true;
                Some('_')
            }
        } else if prev_underscore {
            None
        } else {
            prev_underscore = true;
            Some('_')
        };

        if let Some(c) = mapped {
            out.push(c);
        }
    }

    let trimmed = out.trim_matches('_').to_string();
    let mut final_name = if trimmed.is_empty() {
        "unnamed".to_owned()
    } else {
        trimmed
    };

    if final_name.len() > 80 {
        final_name.truncate(80);
    }

    final_name
}

fn write_instance_meta(
    instance_dir: &Path,
    instance: &Instance,
    referent: Ref,
    stats: &mut Stats,
) -> Result<()> {
    let mut properties: Vec<(String, &Variant)> = instance
        .properties
        .iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    properties.sort_by(|a, b| a.0.cmp(&b.0));

    let mut property_json = Vec::with_capacity(properties.len());
    let mut source_to_write: Option<String> = None;

    for (property_name, value) in properties {
        let mut rendered_value = render_variant(value);

        if property_name == "Source" {
            if let Variant::String(source) = value {
                source_to_write = Some(source.clone());
                rendered_value = format!(
                    "<script source: {} chars, written to Source.lua>",
                    source.chars().count()
                );
            }
        }

        property_json.push(json!({
            "name": property_name,
            "type": format!("{:?}", value.ty()),
            "value": rendered_value,
        }));
    }

    let meta = json!({
        "name": instance.name,
        "class": instance.class.to_string(),
        "referent": referent.to_string(),
        "child_count": instance.children().len(),
        "property_count": property_json.len(),
        "properties": property_json,
    });

    let meta_path = instance_dir.join("_meta.json");
    let meta_bytes =
        serde_json::to_vec_pretty(&meta).context("failed to serialize metadata json")?;
    fs::write(&meta_path, meta_bytes)
        .with_context(|| format!("failed to write {}", meta_path.display()))?;

    if let Some(source) = source_to_write {
        let source_path = instance_dir.join("Source.lua");
        fs::write(&source_path, source)
            .with_context(|| format!("failed to write {}", source_path.display()))?;
        stats.scripts_written += 1;
    }

    Ok(())
}

fn render_variant(value: &Variant) -> String {
    let text = match value {
        Variant::Bool(v) => v.to_string(),
        Variant::Float32(v) => v.to_string(),
        Variant::Float64(v) => v.to_string(),
        Variant::Int32(v) => v.to_string(),
        Variant::Int64(v) => v.to_string(),
        Variant::String(v) => format!("\"{}\"", limit_text(v, 512)),
        Variant::Ref(v) => v.to_string(),
        Variant::BinaryString(v) => {
            format!("<binary: {} bytes>", AsRef::<[u8]>::as_ref(v).len())
        }
        Variant::SharedString(v) => {
            format!(
                "<shared string: {} bytes, hash {}>",
                v.data().len(),
                v.hash()
            )
        }
        Variant::NetAssetRef(v) => {
            format!(
                "<net asset ref: {} bytes, hash {}>",
                v.data().len(),
                v.hash()
            )
        }
        _ => format!("{:?}", value),
    };

    limit_text(&text, 1200)
}

fn limit_text(value: &str, max_chars: usize) -> String {
    let total = value.chars().count();
    if total <= max_chars {
        return value.to_owned();
    }

    let mut out = String::new();
    for ch in value.chars().take(max_chars) {
        out.push(ch);
    }
    out.push_str("...<truncated>");
    out
}
