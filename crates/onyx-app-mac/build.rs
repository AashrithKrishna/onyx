//! Builds the Apple Intelligence bridge (`swift/OnyxIntelligence.swift`) into a static library
//! when this Mac's SDK has Apple's Foundation Models framework (Xcode or Command Line Tools 26 or
//! later), and sets `cfg(onyx_intelligence)`. Without it Onyx builds as before and the assistant
//! works without a model (`features/ai/apple.rs`).
//!
//! The framework is weak-linked: the app still launches on macOS 15, where the bridge reports
//! that the model needs macOS 26.

use std::path::{Path, PathBuf};
use std::process::Command;

const SOURCE: &str = "swift/OnyxIntelligence.swift";
/// Onyx's oldest macOS (`LSMinimumSystemVersion`).
const DEPLOYMENT: &str = "15.5";

fn main() {
    println!("cargo::rustc-check-cfg=cfg(onyx_intelligence)");
    println!("cargo::rerun-if-changed={SOURCE}");
    println!("cargo::rerun-if-env-changed=ONYX_NO_INTELLIGENCE");
    println!("cargo::rerun-if-env-changed=DEVELOPER_DIR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || std::env::var_os("ONYX_NO_INTELLIGENCE").is_some()
    {
        return;
    }
    match build() {
        Ok(()) => println!("cargo::rustc-cfg=onyx_intelligence"),
        Err(why) => println!("cargo::warning=Apple Intelligence is left out of this build: {why}"),
    }
}

fn xcrun(args: &[&str]) -> Option<String> {
    let out = Command::new("xcrun").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn build() -> Result<(), String> {
    let sdk = xcrun(&["--sdk", "macosx", "--show-sdk-path"]).ok_or("no macOS SDK")?;
    let sdk = PathBuf::from(sdk);
    println!(
        "cargo::rerun-if-changed={}",
        sdk.join("System/Library/Frameworks").display()
    );
    if !sdk
        .join("System/Library/Frameworks/FoundationModels.framework")
        .exists()
    {
        return Err(
            "this SDK has no FoundationModels (install Xcode or Command Line Tools 26)".into(),
        );
    }
    let swiftc = xcrun(&["--sdk", "macosx", "--find", "swiftc"]).ok_or("no swiftc")?;
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        other => return Err(format!("unsupported architecture {other:?}")),
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let lib = out.join("libonyx_intelligence.a");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let status = Command::new(&swiftc)
        .args(["-parse-as-library", "-emit-library", "-static", "-O"])
        .args(["-swift-version", "5"])
        .args(["-module-name", "OnyxIntelligence"])
        .args(["-target", &format!("{arch}-apple-macos{DEPLOYMENT}")])
        .arg("-sdk")
        .arg(&sdk)
        .arg(manifest.join(SOURCE))
        .arg("-o")
        .arg(&lib)
        .status()
        .map_err(|e| format!("couldn't run swiftc: {e}"))?;
    // The tools are all here, so a failure is a mistake in the Swift source: stop the build
    // rather than quietly shipping Onyx without Apple Intelligence.
    assert!(
        status.success(),
        "OnyxIntelligence.swift didn't compile (see the errors above); set ONYX_NO_INTELLIGENCE=1 to build without it"
    );
    link(&out, &sdk, Path::new(&swiftc));
    Ok(())
}

fn link(out: &Path, sdk: &Path, swiftc: &Path) {
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=onyx_intelligence");
    // The Swift runtime ships with macOS; the toolchain's copy only satisfies the linker.
    println!(
        "cargo::rustc-link-search=native={}",
        sdk.join("usr/lib/swift").display()
    );
    if let Some(toolchain) = swiftc.parent().and_then(Path::parent) {
        println!(
            "cargo::rustc-link-search=native={}",
            toolchain.join("lib/swift/macosx").display()
        );
    }
    println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    // Weak: macOS 15 has no FoundationModels, and Onyx must still launch there.
    println!("cargo::rustc-link-arg=-Wl,-weak_framework,FoundationModels");
}
