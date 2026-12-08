#![forbid(unsafe_code)]
//! SigmaOS-multifunction-printer-support — CLI over real MFP detection.
//!
//! Commands:
//!   detect              correlate scanners + printers into MFPs
//!   scanners            list SANE scanner devices (scanimage -L)
//!   printers            list CUPS device URIs (lpinfo -v)
//!   find [secs]         bounded sane-find-scanner bus scan (default 30s)

use std::process::ExitCode;
use std::time::Duration;

use multifunction_printer_support::{detect_all, find_scanner_buses, printers, scanners};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-multifunction: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-multifunction <detect|scanners|printers|find [secs]>");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "detect" => match detect_all() {
            Ok(mfps) => {
                if mfps.is_empty() {
                    println!("(no multifunction devices detected)");
                }
                for m in mfps {
                    println!(
                        "{} ip={} print_uris={} scanners={}",
                        m.name,
                        m.ip.as_deref().unwrap_or("-"),
                        m.print_uris.len(),
                        m.scanners.len()
                    );
                    for u in &m.print_uris {
                        println!("    print: {u}");
                    }
                    for s in &m.scanners {
                        println!("    scan:  [{}] {} ({})", s.backend, s.uri, s.description);
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("detection failed: {e}")),
        },
        "scanners" => match scanners() {
            Ok(devs) => {
                for d in devs {
                    println!("[{}] {} — {}", d.backend, d.uri, d.description);
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("scanimage -L failed: {e}")),
        },
        "printers" => match printers() {
            Ok(devs) => {
                for d in devs {
                    println!("{:<8} {}", d.class, d.uri);
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("lpinfo -v failed: {e}")),
        },
        "find" => {
            let secs = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
            match find_scanner_buses(Duration::from_secs(secs)) {
                Ok(out) => {
                    print!("{out}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("sane-find-scanner failed: {e}")),
            }
        }
        _ => usage(),
    }
}
