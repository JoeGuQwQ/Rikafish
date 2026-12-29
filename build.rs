fn main() {
    let compiler = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
        .arg("--version")
        .output()
        .unwrap();
    println!(
        "cargo:rustc-env=RIKA_COMPILER={}",
        String::from_utf8_lossy(&compiler.stdout).trim()
    );
    for key in ["TARGET", "CARGO_CFG_TARGET_FEATURE"] {
        println!(
            "cargo:rustc-env=RIKA_{key}={}",
            std::env::var(key).unwrap_or_default()
        );
    }
    println!("cargo:rerun-if-changed=build.rs");
}
