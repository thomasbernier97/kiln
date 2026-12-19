//! Assembles the bootable disk image: one FAT32 volume holding the Limine
//! UEFI program, its configuration file and the Kiln core.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Result, run};

const IMAGE_SIZE: u64 = 64 * 1024 * 1024;

pub struct ImageSpec<'a> {
    /// The compiled core (an ELF file).
    pub core: &'a Path,
    /// Limine's `BOOTX64.EFI`.
    pub uefi_loader: &'a Path,
    /// Command line handed to the core, for example `mode=test`.
    pub cmdline: &'a str,
    /// Where to write the image.
    pub output: &'a Path,
}

/// The boot loader configuration for an image.
pub fn limine_conf(cmdline: &str) -> String {
    format!(
        "timeout: 0\nquiet: yes\n\n/Kiln\n    protocol: limine\n    path: boot():/boot/kiln\n    cmdline: {cmdline}\n"
    )
}

pub fn build(spec: &ImageSpec) -> Result<()> {
    if spec.cmdline.contains('\n') {
        return Err("the core command line must be a single line".into());
    }
    let dir = spec.output.parent().ok_or("image path has no folder")?;
    fs::create_dir_all(dir)?;

    let conf = with_suffix(spec.output, ".limine.conf");
    fs::write(&conf, limine_conf(spec.cmdline))?;

    // Build under a temporary name so a failed build leaves no broken image.
    let partial = with_suffix(spec.output, ".partial");
    File::create(&partial)?.set_len(IMAGE_SIZE)?;

    mtools("mformat", &partial)
        .args(["-F", "-v", "KILN", "::"])
        .run()?;
    mtools("mmd", &partial)
        .args(["::/EFI", "::/EFI/BOOT", "::/boot"])
        .run()?;
    mtools("mcopy", &partial)
        .arg(spec.uefi_loader)
        .arg("::/EFI/BOOT/BOOTX64.EFI")
        .run()?;
    mtools("mcopy", &partial)
        .arg(&conf)
        .arg("::/limine.conf")
        .run()?;
    mtools("mcopy", &partial)
        .arg(spec.core)
        .arg("::/boot/kiln")
        .run()?;

    fs::rename(&partial, spec.output)?;
    let _ = fs::remove_file(&conf);
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn mtools(tool: &str, image: &Path) -> Command {
    let mut command = Command::new(tool);
    command.env("MTOOLS_SKIP_CHECK", "1").arg("-i").arg(image);
    command
}

trait RunExt {
    fn run(&mut self) -> Result<()>;
}

impl RunExt for Command {
    fn run(&mut self) -> Result<()> {
        run(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_names_the_core_and_passes_the_cmdline() {
        let conf = limine_conf("mode=bench");
        assert!(conf.starts_with("timeout: 0\n"));
        assert!(conf.contains("\n/Kiln\n"));
        assert!(conf.contains("protocol: limine\n"));
        assert!(conf.contains("path: boot():/boot/kiln\n"));
        assert!(conf.ends_with("cmdline: mode=bench\n"));
    }

    #[test]
    fn suffix_is_appended_to_the_whole_name() {
        assert_eq!(
            with_suffix(Path::new("/a/kiln.img"), ".partial"),
            PathBuf::from("/a/kiln.img.partial")
        );
    }
}
