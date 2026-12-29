//! Copies through the command line, and checks the result with an independent read.
#![cfg(windows)]

use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;

fn fiu(from: &Path, to: &Path, more: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fiu"))
        .arg("copy")
        .args([from, to])
        .args(more)
        .output()
        .unwrap()
}

#[track_caller]
fn assert_code(out: &Output, code: i32) {
    assert_eq!(out.status.code(), Some(code), "{out:?}");
}

#[test]
fn names_and_sizes_of_every_kind() {
    let folder = Folder::new();
    let long = ["a long folder name that repeats itself"; 9].join("/");
    let cases = [
        ("empty.bin", 0),
        ("Volcán Irazú — 夏の旅 🦥.mov", 100_000),
        ("two  spaces and 'quotes'.txt", 10),
        (&format!("{long}/file.bin"), 5000),
        ("new/folder/file.bin", 5000),
    ];
    fs::create_dir_all(folder.join(&long)).unwrap();
    for (name, bytes) in cases {
        let from = folder.join(if name.starts_with("new/") { "plain.bin" } else { name });
        fs::write(&from, sample(bytes)).unwrap();
        let to = folder.join("out").join(name);
        for more in [&[][..], &["--verify", "none"], &["--verify", "blake3"]] {
            let out = fiu(&from, &to, more);
            assert_code(&out, 0);
            assert!(fs::read(&to).unwrap() == sample(bytes), "{name}");
            assert!(temporaries(to.parent().unwrap()).is_empty());
            fs::remove_file(&to).unwrap();
        }
    }
}

#[test]
fn streams_dates_and_attributes_arrive() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from.txt"), folder.join("to.txt"));
    fs::write(&from, "content").unwrap();
    fs::write(folder.join("from.txt:note"), "a stream").unwrap();
    let day = Duration::from_secs(24 * 3600);
    let times = FileTimes::new()
        .set_created(SystemTime::now() - day * 900)
        .set_modified(SystemTime::now() - day * 400);
    File::options().write(true).open(&from).unwrap().set_times(times).unwrap();
    let mut permissions = fs::metadata(&from).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&from, permissions).unwrap();

    assert_code(&fiu(&from, &to, &[]), 0);
    let (before, after) = (fs::metadata(&from).unwrap(), fs::metadata(&to).unwrap());
    assert_eq!(before.creation_time(), after.creation_time());
    assert_eq!(before.last_write_time(), after.last_write_time());
    assert_eq!(before.file_attributes(), after.file_attributes());
    assert_eq!(fs::read_to_string(&to).unwrap(), "content");
    assert_eq!(fs::read_to_string(folder.join("to.txt:note")).unwrap(), "a stream");
}

#[test]
fn an_existing_file_stays_as_it_was() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::write(&from, "new").unwrap();
    fs::write(&to, "sentinel").unwrap();
    let out = fiu(&from, &to, &[]);
    assert_code(&out, 1);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("already exists"), "{said}");
    assert!(!said.contains(r"\\?\"), "{said}");
    assert_eq!(fs::read_to_string(&to).unwrap(), "sentinel");
}

#[test]
fn bad_paths_have_their_own_code() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "content").unwrap();
    assert_code(&fiu(&folder.join("missing"), &folder.join("to"), &[]), 2);
    assert_code(&fiu(&folder.join("from"), &folder.join("from"), &[]), 2);
    assert_code(&fiu(folder.path(), &folder.join("to"), &[]), 2);
    assert_code(&fiu(&folder.join("from"), &folder.join("to"), &["--jobs", "33"]), 2);
    assert_code(&fiu(&folder.join("from"), folder.path(), &[]), 2);
    assert_code(&fiu(&folder.join("from"), &folder.join("to"), &["--verify", "maybe"]), 2);
    assert!(!folder.join("to").exists());
}

/// Ctrl+C cannot be sent to a single process, but Ctrl+Break goes through the same handler.
#[test]
fn control_break_cancels_and_cleans_up() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    // Big enough to still be busy when the signal arrives.
    File::create(&from).unwrap().set_len(3 << 30).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_fiu"))
        .arg("copy")
        .args([&from, &to])
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while temporaries(folder.path()).is_empty() {
        assert!(start.elapsed() < Duration::from_secs(30), "the copy never started");
        thread::sleep(Duration::from_millis(2));
    }
    // SAFETY: it only takes numbers. The group is that of our own child.
    assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) }, 0);
    let out = child.wait_with_output().unwrap();
    println!("it took {:?} to stop", start.elapsed());
    assert_code(&out, 130);
    assert!(!to.exists());
    assert!(temporaries(folder.path()).is_empty());
}

#[test]
fn a_folder_arrives_whole_and_says_what_was_left() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir_all(from.join("empty")).unwrap();
    for number in 0..50 {
        fs::write(from.join(format!("{number}.bin")), sample(number * 100)).unwrap();
    }
    let out = fiu(&from, &to, &["--jobs", "4"]);
    assert_code(&out, 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Copied 50 files"), "{out:?}");
    assert_eq!(contents(&from), contents(&to));

    // Again, with one missing and one changed: it adds the first and respects the second.
    fs::remove_file(to.join("7.bin")).unwrap();
    fs::write(to.join("8.bin"), "sentinel").unwrap();
    let out = fiu(&from, &to, &["--jobs", "4"]);
    assert_code(&out, 1);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Copied 1 file,"), "{out:?}");
    assert_eq!(fs::read(to.join("7.bin")).unwrap(), sample(700));
    assert_eq!(fs::read_to_string(to.join("8.bin")).unwrap(), "sentinel");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("49 already existed"), "{said}");
}
