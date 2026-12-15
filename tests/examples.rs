//! The tracked examples compile, and without a warning.

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn examples_compile_without_warnings() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut checked = 0;

    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "wire") {
            continue;
        }

        let output = Command::new(env!("CARGO_BIN_EXE_wire"))
            .args(["check", "--file"])
            .arg(&path)
            .output()
            .unwrap();
        let messages = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && messages.is_empty(),
            "{}:\n{messages}",
            path.display()
        );
        checked += 1;
    }

    assert!(checked > 0, "no example was found");
}
