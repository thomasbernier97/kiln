//! Boots a disk image in QEMU and reports how the run ended.
//!
//! The core ends a run by writing to QEMU's `isa-debug-exit` device, which
//! makes QEMU exit with `(value << 1) | 1`. The core writes 0x10 for pass and
//! 0x11 for fail, so QEMU exits with 33 or 35.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::{Result, output_dir};

const EXIT_PASS: i32 = 33;
const EXIT_FAIL: i32 = 35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The core reported success.
    Pass,
    /// The core reported failure.
    Fail,
    /// QEMU was still running when the time limit passed.
    Timeout,
    /// QEMU ended some other way, for example the machine reset.
    Unexpected(Option<i32>),
}

impl Outcome {
    pub fn from_exit_code(code: Option<i32>) -> Self {
        match code {
            Some(EXIT_PASS) => Outcome::Pass,
            Some(EXIT_FAIL) => Outcome::Fail,
            other => Outcome::Unexpected(other),
        }
    }
}

pub struct Run {
    pub outcome: Outcome,
    /// Everything the machine wrote to its serial port.
    pub serial: String,
    pub elapsed: Duration,
    /// The serial output as it arrived, and when each piece arrived: the
    /// number of bytes received so far and the time since QEMU started.
    raw: Vec<u8>,
    arrivals: Vec<(usize, Duration)>,
}

impl Run {
    /// When `text` had fully arrived on the serial port, measured from the
    /// start of QEMU.
    pub fn arrival_of(&self, text: &str) -> Option<Duration> {
        let needle = text.as_bytes();
        let position = self.raw.windows(needle.len()).position(|w| w == needle)?;
        arrival_time(&self.arrivals, position + needle.len())
    }
}

fn arrival_time(arrivals: &[(usize, Duration)], end: usize) -> Option<Duration> {
    arrivals.iter().find(|(received, _)| *received >= end).map(|(_, when)| *when)
}

/// How QEMU runs the virtual CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cpu {
    /// Hardware virtualisation (KVM): fast, real timings.
    #[default]
    Hardware,
    /// QEMU's own emulator in instruction-counting mode. Slow, but exactly
    /// repeatable: the virtual CPU's time-stamp counter advances by one for
    /// every instruction executed, so a difference between two readings is
    /// an instruction count. Used to gate benchmarks in CI.
    CountInstructions,
}

pub struct Options {
    pub cpu: Cpu,
    /// How many CPU cores the virtual machine has. Ignored in
    /// instruction-counting mode, which always uses one: the count is
    /// shared by all virtual cores, so a second core would disturb it.
    pub cores: u32,
    pub timeout: Duration,
    /// Copy serial output to this process's standard output as it arrives.
    pub echo: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { cpu: Cpu::Hardware, cores: 4, timeout: Duration::from_secs(60), echo: false }
    }
}

/// UEFI firmware: a read-only code file and a template for its settings.
struct Firmware {
    code: PathBuf,
    vars: PathBuf,
}

const FIRMWARE_PLACES: &[(&str, &str)] = &[
    // Arch Linux (edk2-ovmf)
    ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    // Debian and Ubuntu (ovmf)
    ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
    // Fedora (edk2-ovmf)
    ("/usr/share/edk2/ovmf/OVMF_CODE.fd", "/usr/share/edk2/ovmf/OVMF_VARS.fd"),
];

fn find_firmware() -> Result<Firmware> {
    if let (Ok(code), Ok(vars)) = (std::env::var("KILN_OVMF_CODE"), std::env::var("KILN_OVMF_VARS"))
    {
        return Ok(Firmware { code: code.into(), vars: vars.into() });
    }
    for (code, vars) in FIRMWARE_PLACES {
        if Path::new(code).is_file() && Path::new(vars).is_file() {
            return Ok(Firmware { code: code.into(), vars: vars.into() });
        }
    }
    Err("UEFI firmware (OVMF) not found. Install it (Arch: edk2-ovmf, Ubuntu: ovmf) \
         or set KILN_OVMF_CODE and KILN_OVMF_VARS."
        .into())
}

/// True if this user can use KVM.
pub fn kvm_available() -> bool {
    fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_ok()
}

fn accelerator_args(cpu: Cpu) -> Result<Vec<&'static str>> {
    if cpu == Cpu::CountInstructions {
        // `shift=0` means one unit of virtual time per instruction.
        return Ok(vec!["-accel", "tcg", "-cpu", "max", "-icount", "shift=0"]);
    }
    if kvm_available() {
        Ok(vec!["-accel", "kvm", "-cpu", "host"])
    } else if std::env::var_os("KILN_ALLOW_TCG").is_some() {
        eprintln!("xtask: WARNING: KVM is not available; using slow software emulation");
        Ok(vec!["-accel", "tcg", "-cpu", "max"])
    } else {
        Err("KVM is not available (cannot open /dev/kvm). Kiln is meant to run with KVM. \
             Set KILN_ALLOW_TCG=1 to use slow software emulation instead."
            .into())
    }
}

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Held while a virtual machine runs: within one process they take turns.
///
/// Several of Kiln's tests depend on the virtual machine getting the CPU
/// time it asks for (timer ticks arriving on time, the clock calibration).
/// Cargo runs the tests of one test program at the same time, and eleven
/// four-core virtual machines at once on a four-CPU machine starve each
/// other: on GitHub a core then saw 11 timer ticks in 20 ms instead of 20.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Boots `image` and waits for the machine to stop or the time limit to pass.
/// Only one virtual machine runs at a time in a process; a second call
/// waits for the first to finish.
pub fn run(image: &Path, options: &Options) -> Result<Run> {
    let firmware = find_firmware()?;
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());

    // The firmware writes to its settings file, so each run gets a fresh copy.
    let run_dir = output_dir().join("run");
    fs::create_dir_all(&run_dir)?;
    let id = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let vars = run_dir.join(format!("ovmf-vars-{}-{id}.fd", std::process::id()));
    fs::copy(&firmware.vars, &vars)?;

    let cores = if options.cpu == Cpu::CountInstructions { 1 } else { options.cores.max(1) };
    // `KILN_QEMU_CPUS=4` (or a list such as `0-3`) confines QEMU to those
    // host CPUs, which makes timings steadier. See
    // docs/notes/two-speed-timing.md.
    let mut command = match std::env::var("KILN_QEMU_CPUS") {
        Ok(cpus) if !cpus.is_empty() => {
            let mut command = Command::new("taskset");
            command.args(["--cpu-list", &cpus, "qemu-system-x86_64"]);
            command
        }
        _ => Command::new("qemu-system-x86_64"),
    };
    command
        .args(["-machine", "q35", "-m", "256M", "-smp", &cores.to_string()])
        .args(accelerator_args(options.cpu)?)
        .arg("-drive")
        .arg(format!("if=pflash,format=raw,readonly=on,file={}", firmware.code.display()))
        .arg("-drive")
        .arg(format!("if=pflash,format=raw,file={}", vars.display()))
        .arg("-drive")
        .arg(format!("if=virtio,format=raw,readonly=on,file={}", image.display()))
        .args(["-device", "isa-debug-exit,iobase=0xf4,iosize=0x04"])
        .args(["-serial", "stdio", "-display", "none", "-monitor", "none"])
        .args(["-nic", "none", "-no-reboot"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());

    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start qemu-system-x86_64: {e}. Is QEMU installed?"))?;

    let mut stdout = child.stdout.take().expect("stdout was piped");
    let echo = options.echo;
    let reader = std::thread::spawn(move || {
        let mut serial = Vec::new();
        let mut arrivals = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut chunk) {
            if n == 0 {
                break;
            }
            serial.extend_from_slice(&chunk[..n]);
            arrivals.push((serial.len(), started.elapsed()));
            if echo {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(&chunk[..n]);
                let _ = out.flush();
            }
        }
        (serial, arrivals)
    });

    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= options.timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let elapsed = started.elapsed();
    let (raw, arrivals) = reader.join().unwrap_or_default();
    let _ = fs::remove_file(&vars);

    if status.is_none() {
        save_timeout_log(image, &raw, options.timeout);
    }
    let outcome = match status {
        None => Outcome::Timeout,
        Some(status) => Outcome::from_exit_code(status.code()),
    };
    Ok(Run { outcome, serial: clean(&raw), elapsed, raw, arrivals })
}

/// Keeps what the machine printed before a timeout, so that a run that hung
/// can be diagnosed afterwards. Logs go to `target/kiln/timeouts/`.
fn save_timeout_log(image: &Path, raw: &[u8], timeout: Duration) {
    let dir = output_dir().join("timeouts");
    let name = image.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("{name}-{stamp}-{}.log", std::process::id()));
    let saved = fs::create_dir_all(&dir).and_then(|()| fs::write(&path, clean(raw)));
    match saved {
        Ok(()) => eprintln!(
            "xtask: QEMU was still running after {} s; serial output saved to {}",
            timeout.as_secs(),
            path.display()
        ),
        Err(error) => eprintln!("xtask: QEMU timed out, and saving its output failed: {error}"),
    }
}

/// Serial output as text, without the terminal control sequences the
/// firmware emits and with plain line endings.
fn clean(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                // Parameters, then one final letter.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            '\u{1b}' | '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_map_to_outcomes() {
        assert_eq!(Outcome::from_exit_code(Some(33)), Outcome::Pass);
        assert_eq!(Outcome::from_exit_code(Some(35)), Outcome::Fail);
        assert_eq!(Outcome::from_exit_code(Some(0)), Outcome::Unexpected(Some(0)));
        assert_eq!(Outcome::from_exit_code(Some(1)), Outcome::Unexpected(Some(1)));
        assert_eq!(Outcome::from_exit_code(None), Outcome::Unexpected(None));
    }

    #[test]
    fn arrival_time_is_that_of_the_piece_completing_the_text() {
        let ms = Duration::from_millis;
        let arrivals = [(10, ms(5)), (20, ms(9)), (35, ms(30))];
        assert_eq!(arrival_time(&arrivals, 1), Some(ms(5)));
        assert_eq!(arrival_time(&arrivals, 10), Some(ms(5)));
        assert_eq!(arrival_time(&arrivals, 11), Some(ms(9)));
        assert_eq!(arrival_time(&arrivals, 35), Some(ms(30)));
        assert_eq!(arrival_time(&arrivals, 36), None);
    }

    #[test]
    fn clean_strips_control_sequences_and_carriage_returns() {
        assert_eq!(clean(b"\x1b[2J\x1b[01;01Hkiln: hi\r\nnext\r\n"), "kiln: hi\nnext\n");
        assert_eq!(clean(b"plain"), "plain");
    }
}
