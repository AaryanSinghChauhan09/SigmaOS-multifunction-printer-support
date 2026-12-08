#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-multifunction-printer-support: real MFP detection.
//!
//! Correlates CUPS device URIs (`lpinfo -v`) with SANE scanner devices
//! (`scanimage -L`, `sane-find-scanner`) to identify multifunction
//! devices — the same physical unit offering print + scan.
//!
//! Env overrides: `SIGMAOS_LPINFO`, `SIGMAOS_SCANIMAGE`,
//! `SIGMAOS_SANE_FIND_SCANNER`.

use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn bin(env: &str, default: &str) -> PathBuf {
    std::env::var(env)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(default))
}

fn run(env: &str, default: &str, args: &[&str]) -> io::Result<String> {
    let out = Command::new(bin(env, default))
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "{default} {} failed",
            args.join(" ")
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------- scanimage -L ----------

/// A SANE scanner device.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannerDevice {
    /// Backend prefix (`escl`, `airscan`, `hpaio`, `pixma`, `net`, ...).
    pub backend: String,
    /// Device URI as reported.
    pub uri: String,
    /// Human description (may contain commas, e.g. `platen,adf scanner`).
    pub description: String,
}

/// Parse `scanimage -L` output:
/// `device \`escl:https://192.168.1.91:443' is a Canon MF240 platen,adf scanner`
/// `device \`airscan:e1:Canon MF240' is a eSCL Canon MF240 ip=192.168.1.91`
pub fn parse_scanimage_l(text: &str) -> Vec<ScannerDevice> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("device `") else {
            continue;
        };
        // URI is between backtick and closing apostrophe: `URI'
        let Some(end) = rest.find("' is a ") else {
            continue;
        };
        let uri = &rest[..end];
        let desc = rest[end + "' is a ".len()..].trim().to_string();
        if uri.is_empty() || desc.is_empty() {
            continue;
        }
        let backend = uri.split(':').next().unwrap_or("").to_string();
        out.push(ScannerDevice {
            backend,
            uri: uri.to_string(),
            description: desc,
        });
    }
    out
}

/// Enumerate scanners via `scanimage -L`.
pub fn scanners() -> io::Result<Vec<ScannerDevice>> {
    Ok(parse_scanimage_l(&run(
        "SIGMAOS_SCANIMAGE",
        "scanimage",
        &["-L"],
    )?))
}

// ---------- lpinfo -v ----------

/// CUPS device URI (minimal copy of the printer-discovery parser).
#[derive(Debug, Clone, PartialEq)]
pub struct PrintDevice {
    /// `network`, `direct`, ...
    pub class: String,
    /// URI string.
    pub uri: String,
}

/// Parse `lpinfo -v` output.
pub fn parse_lpinfo_v(text: &str) -> Vec<PrintDevice> {
    text.lines()
        .filter_map(|line| {
            let mut it = line.splitn(2, char::is_whitespace);
            let (class, rest) = (it.next()?, it.next()?);
            let uri = rest.trim();
            if uri.is_empty() {
                return None;
            }
            Some(PrintDevice {
                class: class.to_string(),
                uri: uri.to_string(),
            })
        })
        .collect()
}

/// Enumerate print devices via `lpinfo -v`.
pub fn printers() -> io::Result<Vec<PrintDevice>> {
    Ok(parse_lpinfo_v(&run("SIGMAOS_LPINFO", "lpinfo", &["-v"])?))
}

// ---------- correlation ----------

/// An IP address found in a URI or description.
fn extract_ip(s: &str) -> Option<String> {
    // crude IPv4 finder
    for tok in s.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
        let parts: Vec<&str> = tok.split('.').collect();
        if parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok()) {
            return Some(tok.to_string());
        }
    }
    None
}

/// A detected multifunction device.
#[derive(Debug, Clone, PartialEq)]
pub struct MfpDevice {
    /// Best display name.
    pub name: String,
    /// IP if known.
    pub ip: Option<String>,
    /// Print URIs pointing at this device.
    pub print_uris: Vec<String>,
    /// Scanner backends/URIs.
    pub scanners: Vec<ScannerDevice>,
    /// Whether it does both print and scan.
    pub multifunction: bool,
}

/// Correlate scanners and printers into MFP devices.
///
/// Matching strategy: exact IP equality first; then normalized name
/// containment (scanner description contains printer dnssd name or
/// vice versa).
pub fn detect(scan_devs: &[ScannerDevice], print_devs: &[PrintDevice]) -> Vec<MfpDevice> {
    let mut mfps: Vec<MfpDevice> = Vec::new();
    // Index scanners by IP.
    let scan_ip: Vec<Option<String>> = scan_devs
        .iter()
        .map(|s| extract_ip(&s.uri).or_else(|| extract_ip(&s.description)))
        .collect();
    let print_ip: Vec<Option<String>> = print_devs.iter().map(|p| extract_ip(&p.uri)).collect();

    for (pi, p) in print_devs.iter().enumerate() {
        // Find scanners matching this printer by IP or name.
        let mut matched: Vec<ScannerDevice> = Vec::new();
        for (si, s) in scan_devs.iter().enumerate() {
            let ip_match = match (&scan_ip[si], &print_ip[pi]) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            };
            // dnssd name match: printer URI contains scanner description's
            // leading model tokens, or scanner desc mentions printer name.
            let name_match = {
                let uri_l = p.uri.to_lowercase();
                let desc_l = s.description.to_lowercase();
                // take first two alnum words of scanner desc as model hint
                let words: Vec<&str> = desc_l
                    .split(|c: char| !(c.is_ascii_alphanumeric()))
                    .filter(|w| w.len() > 2)
                    .collect();
                words.iter().take(2).all(|w| uri_l.contains(w)) && !words.is_empty()
            };
            if ip_match || name_match {
                matched.push(s.clone());
            }
        }
        if matched.is_empty() {
            continue;
        }
        // Group by (ip or name) to merge multiple URIs for one device.
        let ip = print_ip[pi]
            .clone()
            .or_else(|| scan_ip.iter().flatten().next().cloned());
        let name = {
            // model-ish base: description up to first comma (function list)
            matched[0]
                .description
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        };
        // merge into existing MFP with same ip+name
        if let Some(existing) = mfps.iter_mut().find(|m| m.ip == ip && m.name == name) {
            existing.print_uris.push(p.uri.clone());
            for s in matched {
                if !existing.scanners.contains(&s) {
                    existing.scanners.push(s);
                }
            }
        } else {
            mfps.push(MfpDevice {
                name,
                ip,
                print_uris: vec![p.uri.clone()],
                scanners: matched,
                multifunction: true,
            });
        }
    }
    mfps
}

/// Full detection: enumerate both subsystems and correlate.
pub fn detect_all() -> io::Result<Vec<MfpDevice>> {
    let scans = scanners()?;
    let prints = printers()?;
    Ok(detect(&scans, &prints))
}

// ---------- sane-find-scanner ----------

/// Bounded `sane-find-scanner` run returning raw text.
pub fn find_scanner_buses(dur: Duration) -> io::Result<String> {
    let mut child = Command::new(bin("SIGMAOS_SANE_FIND_SCANNER", "sane-find-scanner"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = std::time::Instant::now() + dur;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = String::new();
    use std::io::Read;
    if let Some(mut so) = child.stdout.take() {
        so.read_to_string(&mut out)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scanimage_real() {
        let text = "device `escl:https://192.168.1.91:443' is a Canon MF240 platen,adf scanner\n\
                    device `airscan:e1:Canon MF240' is a eSCL Canon MF240 ip=192.168.1.91\n";
        let devs = parse_scanimage_l(text);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].backend, "escl");
        assert_eq!(devs[0].uri, "escl:https://192.168.1.91:443");
        assert_eq!(devs[0].description, "Canon MF240 platen,adf scanner");
        assert_eq!(devs[1].backend, "airscan");
    }

    #[test]
    fn detect_correlates_by_ip() {
        let scans = vec![ScannerDevice {
            backend: "escl".into(),
            uri: "escl:https://192.168.1.91:443".into(),
            description: "Canon MF240 platen,adf scanner".into(),
        }];
        let prints = vec![PrintDevice {
            class: "network".into(),
            uri: "dnssd://Canon%20MF240._ipp._tcp.local/?uuid=x".into(),
        }];
        // no IP in printer URI → name match path: scanner desc words
        // "canon","mf240" both appear in uri → match
        let mfps = detect(&scans, &prints);
        assert_eq!(mfps.len(), 1);
        assert!(mfps[0].multifunction);
        assert_eq!(mfps[0].scanners.len(), 1);
    }

    #[test]
    fn detect_by_ip_when_present() {
        let scans = vec![ScannerDevice {
            backend: "net".into(),
            uri: "net:192.168.1.50:5555".into(),
            description: "HP OfficeJet scanner".into(),
        }];
        let prints = vec![PrintDevice {
            class: "network".into(),
            uri: "ipp://192.168.1.50/ipp/print".into(),
        }];
        let mfps = detect(&scans, &prints);
        assert_eq!(mfps.len(), 1);
        assert_eq!(mfps[0].ip.as_deref(), Some("192.168.1.50"));
    }

    #[test]
    fn extract_ip_works() {
        assert_eq!(
            extract_ip("ip=192.168.1.91").as_deref(),
            Some("192.168.1.91")
        );
        assert_eq!(
            extract_ip("https://10.0.0.1:631/x").as_deref(),
            Some("10.0.0.1")
        );
        assert_eq!(extract_ip("no ip here"), None);
    }
}
