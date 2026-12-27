//! Standalone live probe for LINE's native PC LEGY Thrift endpoints (`DESKTOPMAC`).
//! Does not touch sen's real state directory.
use anyhow::{Context, Result};
use qrcodegen::{QrCode, QrCodeEcc};
use sen::client::{DEFAULT_CLIENT_VERSION, NetworkActivity, http::CancelToken, pairing};
use std::sync::Arc;

fn print_ascii_qr(url: &str) {
    let qr = QrCode::encode_text(url, QrCodeEcc::Medium).expect("QR encode");
    let size = qr.size();
    for y in (-2..size + 2).step_by(2) {
        let mut line = String::with_capacity((size + 4) as usize);
        for x in -2..size + 2 {
            let top = x >= 0 && y >= 0 && x < size && y < size && qr.get_module(x, y);
            let bot = x >= 0 && y + 1 >= 0 && x < size && y + 1 < size && qr.get_module(x, y + 1);
            let ch = match (top, bot) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            };
            line.push(ch);
        }
        println!("{line}");
    }
}

fn main() -> Result<()> {
    if std::env::var_os("SEN_CREDENTIALS").is_none() {
        // SAFETY: called at program startup before any threads are spawned.
        // The harness feature intentionally stubs out the desktop keyring; this probe
        // writes its temporary session only inside a tempdir deleted on exit.
        unsafe { std::env::set_var("SEN_CREDENTIALS", "plaintext-file") };
    }
    let dir = tempfile::tempdir()?;
    let session_path = dir.path().join("probe-session.json");
    let version = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_CLIENT_VERSION.to_owned());
    println!("LEGY PC probe using DESKTOPMAC {version}");
    println!("Temporary session path: {}", session_path.display());
    println!("WARNING: signing in occupies LINE's PC desktop slot.");

    let cancel = Arc::new(CancelToken::new());
    let mut client = pairing::probe_sign_in(
        &session_path,
        &version,
        NetworkActivity::default(),
        &cancel,
        |url| {
            println!("Scan QR URL: {url}");
            print_ascii_qr(url);
        },
        |pin| println!("Enter PIN on phone: {pin}"),
        |stage| println!("Stage: {stage:?}"),
    )?;

    let profile = client.online_profile().context("getProfile failed")?;
    println!(
        "Profile MID length: {}",
        profile["mid"].as_str().unwrap_or("").len()
    );
    println!(
        "Profile displayName: {}",
        profile["displayName"].as_str().unwrap_or("")
    );
    let rev = client
        .latest_revision()
        .context("getLastOpRevision failed")?;
    println!("Latest operation revision: {rev}");
    client.refresh_token().context("refresh_token failed")?;
    println!("Token refresh succeeded.");
    Ok(())
}
