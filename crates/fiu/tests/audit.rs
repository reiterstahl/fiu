//! Lists of sums through the command line.
#![cfg(windows)]

use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{OpenOptionsExt, symlink_dir};
use std::path::Path;
use std::process::{Command, Output};

/// Of "abc", as published by NIST, and of nothing.
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const NOTHING: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[track_caller]
fn fiu(args: &[&OsStr], code: i32) -> (String, String) {
    let Output { status, stdout, stderr } = Command::new(env!("CARGO_BIN_EXE_fiu"))
        .args(args)
        .env("LOCALAPPDATA", env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let (out, err) = (text(stdout), text(stderr));
    assert_eq!(status.code(), Some(code), "{out}\n{err}");
    (out, err)
}

#[track_caller]
fn sums(folder: &Path, code: i32) -> (String, String) {
    fiu(&["sums".as_ref(), folder.as_ref()], code)
}

#[track_caller]
fn check(list: &Path, code: i32) -> (String, String) {
    fiu(&["check".as_ref(), list.as_ref()], code)
}

/// What Windows itself says, with a program that is not ours.
fn by_windows(path: &Path) -> String {
    let out = Command::new("certutil").arg("-hashfile").arg(path).arg("SHA256").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.lines().nth(1).unwrap().replace(' ', "").trim().to_owned()
}

#[test]
fn a_list_is_made_and_the_folder_is_as_it_says() {
    let folder = Folder::new();
    let root = folder.join("photos");
    let deep = root.join("Volcán Irazú 夏 🦥/two  spaces");
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir(root.join("empty")).unwrap();
    fs::write(root.join("b.txt"), "abc").unwrap();
    fs::write(root.join("a.txt"), "").unwrap();
    // Around a page, a block, and where another thread begins to read.
    for size in [1, 4095, 4096, 4097, 1 << 20, (1 << 20) + 1, (16 << 20) - 1, 16 << 20, 17_000_001]
    {
        fs::write(deep.join(format!("{size}.bin")), sample(size)).unwrap();
    }
    let before = contents(&root);

    let (out, _) = sums(&root, 0);
    let list = root.join("photos.sha256");
    assert!(out.contains("11 files in the list"), "{out}");
    assert!(out.trim_end().ends_with(r"photos\photos.sha256") && !out.contains(r"\\?\"), "{out}");
    let text = fs::read_to_string(&list).unwrap();
    assert!(text.contains(&format!("{NOTHING} *a.txt\n{ABC} *b.txt\n")), "{text}");
    for size in [4097, 17_000_001] {
        let sum = by_windows(&deep.join(format!("{size}.bin")));
        let line = format!("{sum} *Volcán Irazú 夏 🦥/two  spaces/{size}.bin\n");
        assert!(text.contains(&line), "{line}\n{text}");
    }
    let mut after = contents(&root);
    after.remove(Path::new("photos.sha256"));
    assert!(after == before, "nothing else may be touched");
    assert!(temporaries(&root).is_empty());

    let (out, err) = check(&list, 0);
    assert!(out.contains("11 files are as the list says") && err.is_empty(), "{out}\n{err}");
    assert!(!out.contains("Not in the list"), "{out}");
    // Several at once, and the list in another place.
    let other = folder.join("other.sha256");
    let (jobs, eight) = (OsStr::new("--jobs"), OsStr::new("8"));
    fiu(&["sums".as_ref(), jobs, eight, root.as_ref(), other.as_ref()], 0);
    let other_text = fs::read_to_string(&other).unwrap();
    assert!(text.lines().all(|line| other_text.contains(line)), "{other_text}");
    assert_eq!(other_text.lines().count(), 12, "the first list is one more file");
    fiu(&["check".as_ref(), other.as_ref(), root.as_ref(), jobs, eight], 0);
}

#[test]
fn what_is_wrong_is_told_one_by_one() {
    let folder = Folder::new();
    let root = folder.join("data");
    fs::create_dir_all(root.join("inside")).unwrap();
    for name in ["same.txt", "changed.txt", "gone.txt", "inside/used.txt"] {
        fs::write(root.join(name), sample(5000)).unwrap();
    }
    sums(&root, 0);
    let list = root.join("data.sha256");
    // The same size and date, and only one bit.
    let path = root.join("changed.txt");
    let date = fs::metadata(&path).unwrap().modified().unwrap();
    let mut content = sample(5000);
    content[2500] ^= 1;
    fs::write(&path, content).unwrap();
    File::options().write(true).open(&path).unwrap().set_modified(date).unwrap();
    fs::remove_file(root.join("gone.txt")).unwrap();
    fs::create_dir_all(root.join("new/folder")).unwrap();
    fs::write(root.join("new/folder/x"), "x").unwrap();
    fs::write(root.join("inside/y"), "y").unwrap();
    fs::create_dir(root.join("nothing in it")).unwrap();
    let in_use =
        File::options().read(true).share_mode(0).open(root.join("inside/used.txt")).unwrap();

    let (out, err) = check(&list, 1);
    assert!(err.contains("changed.txt: it is not the same file."), "{err}");
    assert!(err.contains("gone.txt: it is not there."), "{err}");
    assert!(err.contains(r"used.txt: it could not be read"), "{err}");
    assert!(err.contains("1 are not the same. 1 are missing. 1 are not known."), "{err}");
    assert!(out.contains("1 files are as the list says"), "{out}");
    let extra: Vec<_> = out.lines().filter_map(|l| l.strip_prefix("Not in the list: ")).collect();
    assert_eq!(extra, [r"inside\y", "new"], "{out}");
    drop(in_use);

    // What could not be read is not in the list, and the code says so.
    let _in_use = File::options().read(true).share_mode(0).open(root.join("same.txt")).unwrap();
    let (_, err) = sums(&root, 1);
    assert!(err.contains("same.txt: it could not be read"), "{err}");
    let text = fs::read_to_string(root.join("data (2).sha256")).unwrap();
    assert!(!text.contains("same.txt") && text.contains("changed.txt"), "{text}");
}

#[test]
fn a_list_cannot_send_fiu_anywhere_else() {
    let folder = Folder::new();
    let root = folder.join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("good"), "abc").unwrap();
    fs::write(folder.join("secret"), "abc").unwrap();
    let secret = folder.join("secret");
    let secret = secret.display();
    let list = root.join("evil.sha256");
    let text = format!(
        "{ABC} *good\n{ABC} *../secret\n{ABC} *{secret}\n{ABC} *//127.0.0.1/c$/x\n{ABC} *good:x\n"
    );
    fs::write(&list, text).unwrap();
    let (out, err) = check(&list, 1);
    assert!(out.contains("1 files are as the list says"), "{out}");
    assert!(err.contains("4 lines of the list were not understood. The first one is 2."), "{err}");
}

#[test]
fn links_are_not_followed() {
    let folder = Folder::new();
    let root = folder.join("data");
    fs::create_dir_all(folder.join("outside")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(folder.join("outside/file"), "abc").unwrap();
    fs::write(root.join("good"), "abc").unwrap();
    if let Err(error) = symlink_dir(folder.join("outside"), root.join("link")) {
        eprintln!("links cannot be created here: {error}");
        return;
    }
    let (_, err) = sums(&root, 1);
    assert!(err.contains("link: it is a link"), "{err}");
    let list = root.join("data.sha256");
    assert!(!fs::read_to_string(&list).unwrap().contains("link"));
    fs::write(&list, format!("{ABC} *good\n{ABC} *link/file\n")).unwrap();
    let (out, err) = check(&list, 1);
    assert!(err.contains(r"link\file: it is a link"), "{err}");
    assert!(out.contains("1 files are as the list says"), "{out}");
    // To remove it without touching where it leads.
    fs::remove_dir(root.join("link")).unwrap();
}

#[test]
fn one_file_and_lists_from_elsewhere() {
    let folder = Folder::new();
    let file = folder.join("Setup.ISO");
    fs::write(&file, "abc").unwrap();
    fs::write(folder.join("unrelated"), "x").unwrap();
    let (_, err) = sums(&file, 0);
    assert!(err.is_empty(), "{err}");
    let list = folder.join("Setup.ISO.sha256");
    assert_eq!(fs::read_to_string(&list).unwrap(), format!("{ABC} *Setup.ISO\n"));
    check(&list, 0);
    // Another program, with its own ways, and with the name in small letters.
    fs::write(&list, format!("\u{FEFF}; hello\r\n{}  setup.iso\r\n", ABC.to_uppercase())).unwrap();
    check(&list, 0);
    // From the folder where the list is.
    let out = Command::new(env!("CARGO_BIN_EXE_fiu"))
        .args(["check", "Setup.ISO.sha256"])
        .current_dir(folder.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn what_makes_no_sense_is_refused_and_nothing_is_left() {
    let folder = Folder::new();
    let root = folder.join("data");
    fs::create_dir(&root).unwrap();
    let (_, err) = sums(&root, 2);
    assert!(err.contains("there are no files in it"), "{err}");
    fs::write(root.join("a"), "abc").unwrap();
    let taken = folder.join("taken");
    fs::write(&taken, "mine").unwrap();
    fiu(&["sums".as_ref(), root.as_ref(), taken.as_ref()], 2);
    assert_eq!(fs::read(&taken).unwrap(), b"mine");
    let (_, err) = check(&taken, 2);
    assert!(err.contains("taken: it is not a list"), "{err}");
    let nowhere = folder.join("nowhere");
    let (_, err) = fiu(&["check".as_ref(), taken.as_ref(), nowhere.as_ref()], 2);
    assert!(err.contains("nowhere: "), "the one that is missing is the folder: {err}");
    sums(&nowhere, 2);
    check(&folder.join("nowhere.sha256"), 2);
    assert!(temporaries(&root).is_empty() && temporaries(folder.path()).is_empty());
}

#[test]
fn a_name_that_is_not_text_is_told() {
    let folder = Folder::new();
    let root = folder.join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), "abc").unwrap();
    let name = std::ffi::OsString::from_wide(&[0xD83E, u16::from(b'x')]);
    fs::write(root.join(name), "abc").unwrap();
    let (out, err) = sums(&root, 1);
    assert!(err.contains("its name cannot be written in a list"), "{err}");
    assert!(out.contains("1 files in the list"), "{out}");
    let (out, _) = check(&root.join("data.sha256"), 0);
    assert!(out.contains("Not in the list"), "{out}");
}

#[test]
fn a_copy_leaves_its_list() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir(&from).unwrap();
    fs::write(from.join("a"), "abc").unwrap();
    let sums: &OsStr = "--sums".as_ref();
    let unchecked = ["--verify".as_ref(), "none".as_ref()];
    let copy = ["copy".as_ref(), from.as_ref(), to.as_ref(), sums];
    let (_, err) = fiu(&[&copy[..], &unchecked].concat(), 2);
    assert!(err.contains("needs the copy to be verified") && !to.exists(), "{err}");
    let (out, _) = fiu(&copy, 0);
    assert!(out.contains(r"The sums are in ") && out.contains(r"to\to.sha256"), "{out}");
    assert_eq!(fs::read_to_string(to.join("to.sha256")).unwrap(), format!("{ABC} *a\n"));
    check(&to.join("to.sha256"), 0);
}

#[test]
fn a_list_of_one_thing_says_nothing_of_the_others() {
    let folder = Folder::new();
    let root = folder.join("drive");
    for path in ["Videos/a.mp4", "Videos/b.mp4", "Other/c.mp4", "d.mp4"] {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), path).unwrap();
    }
    sums(&root.join("d.mp4"), 0);
    let (out, _) = check(&root.join("d.mp4.sha256"), 0);
    assert!(out.contains("1 files are as") && !out.contains("Not in the list"), "{out}");

    let (out, _) = sums(&root, 0);
    assert!(out.contains("5 files in the list"), "{out}");
    let all = fs::read_to_string(root.join("drive.sha256")).unwrap();
    let videos: String = all.split_inclusive('\n').filter(|it| it.contains("*Videos/")).collect();
    let list = root.join("Videos.sha256");
    // Windows does not tell capital letters apart.
    fs::write(&list, videos.replace("Videos", "VIDEOS")).unwrap();
    fs::write(root.join("Videos/new.mp4"), "new").unwrap();
    let (out, _) = check(&list, 0);
    let extra: Vec<_> = out.lines().filter_map(|l| l.strip_prefix("Not in the list: ")).collect();
    assert_eq!(extra, [r"Videos\new.mp4"], "{out}");
}
