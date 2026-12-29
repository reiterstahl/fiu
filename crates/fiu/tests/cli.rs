use std::process::Command;

fn fiu(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_fiu")).args(args).output().unwrap()
}

#[test]
fn version_is_printed() {
    let out = fiu(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        concat!("fiu ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn copying_is_refused_until_it_exists() {
    let out = fiu(&["copy", "a", "b"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot copy anything yet"));
}
