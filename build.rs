// Modified by Loom (derived from herdrdev/herdr, Apache-2.0).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_ID");
    println!("cargo:rerun-if-env-changed=HERDR_BUILD_COMMIT");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_macos_reader();
    }
}

fn build_macos_reader() {
    use std::path::PathBuf;
    use std::process::Command;

    let src = PathBuf::from("src/platform/macos/reader.m");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=src/platform/macos/reader.html");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    let obj = out_dir.join("loom_reader.o");
    let lib = out_dir.join("libloom_reader.a");

    let mut clang = Command::new("clang");
    clang
        .arg("-c")
        .arg("-fobjc-arc")
        .arg("-O2")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-parameter");
    if let Ok(target) = std::env::var("TARGET") {
        clang.arg("-target").arg(target);
    }
    let status = clang
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("failed to invoke clang for macOS Loom reader");
    assert!(
        status.success(),
        "clang failed compiling src/platform/macos/reader.m"
    );

    let ar_status = Command::new("ar")
        .args(["crus"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libloom_reader.a");
    assert!(ar_status.success(), "ar failed creating libloom_reader.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=loom_reader");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=WebKit");
}
