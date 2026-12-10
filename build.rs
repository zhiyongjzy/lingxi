use std::{env, path::PathBuf, process::Command};

fn main() {
    for path in [
        "patches/smithay-0.7.0",
        "scripts/smithay_patch.py",
        "scripts/prepare-smithay.py",
        ".build-deps/smithay-0.7.0",
        ".build-deps/smithay-0.7.0.state.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=LINGXI_SMITHAY_CRATE");
    println!("cargo:rerun-if-env-changed=LINGXI_PYTHON");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let python = env::var_os("LINGXI_PYTHON").unwrap_or_else(|| "python3".into());
    let status = Command::new(python)
        .arg(root.join("scripts/prepare-smithay.py"))
        .args(["--offline", "--verify"])
        .current_dir(root)
        .status()
        .expect("Python 3 is required to verify the reviewed Smithay patch");
    assert!(
        status.success(),
        "Smithay source is missing, stale or modified. Run python3 scripts/cargo.py build --locked"
    );
}
