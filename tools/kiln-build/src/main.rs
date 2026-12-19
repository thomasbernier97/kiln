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
    match args.next().as_deref() {
        Some("image") => {}
        Some("precompile") => {
            let input = PathBuf::from(args.next().ok_or(USAGE)?);
            let output = PathBuf::from(args.next().ok_or(USAGE)?);
            return kiln_build::precompile::file(&input, &output);
        }
        _ => return Err(USAGE.into()),
    }
    let (mut core, mut output, mut cmdline, mut cache) = (None, None, String::new(), None);
    let mut programs = Vec::new();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--core" => core = Some(PathBuf::from(value)),
            "--output" => output = Some(PathBuf::from(value)),
            "--cmdline" => cmdline = value,
            "--cache" => cache = Some(PathBuf::from(value)),
            "--program" => {
                let path = PathBuf::from(value);
                let name = path
                    .file_name()
                    .ok_or(USAGE)?
                    .to_string_lossy()
                    .into_owned();
                programs.push((name, path));
            }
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
        programs: &programs,
        output: &output,
    })?;
    println!("{}", output.display());
    Ok(())
}
