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
fn wrong_arguments_are_explained() {
    for args in [
        &[][..],
        &["rename", "a", "b"],
        &["copy", "a"],
        &["copy", "a", "b", "--fast"],
        &["sums"],
        &["check", "a", "b", "c"],
        &["sums", "a", "--jobs", "0"],
    ] {
        let out = fiu(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage: fiu copy"));
    }
}

#[test]
fn the_help_tells_the_defaults() {
    let help = String::from_utf8(fiu(&["--help"]).stdout).unwrap();
    assert!(help.contains("with the source (default)"));
    assert!(help.contains("--strict"));
}
