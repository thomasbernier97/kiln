//! `kiln-build image --core <file> --output <file> [--cmdline <text>]`

use std::path::PathBuf;
use std::process::ExitCode;

use kiln_build::{Result, image, limine};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("kiln-build: {error}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str =
    "usage: kiln-build image --core <file> --output <file> [--cmdline <text>] [--cache <dir>]";

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("image") {
        return Err(USAGE.into());
    }
    let (mut core, mut output, mut cmdline, mut cache) = (None, None, String::new(), None);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--core" => core = Some(PathBuf::from(value)),
            "--output" => output = Some(PathBuf::from(value)),
            "--cmdline" => cmdline = value,
            "--cache" => cache = Some(PathBuf::from(value)),
            _ => return Err(USAGE.into()),
        }
    }
    let core = core.ok_or(USAGE)?;
    let output = output.ok_or(USAGE)?;
    let cache = cache.unwrap_or_else(|| PathBuf::from("target/kiln/cache"));
    let uefi_loader = limine::uefi_loader(&cache)?;
    image::build(&image::ImageSpec {
        core: &core,
        uefi_loader: &uefi_loader,
        cmdline: &cmdline,
        output: &output,
    })?;
    println!("{}", output.display());
    Ok(())
}
