<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="arte/fiu-animado-fondo-oscuro.svg">
  <img src="arte/fiu-animado.svg" width="288" alt="Fiu">
</picture>

**Drag it. Fiu. It's there, and it's intact.**

A simple file copier for Windows with one obsession: that your files arrive *whole*.

Sibling of **[Zas](https://github.com/reiterstahl/zas)**, the image viewer, and **[Pidi](https://github.com/reiterstahl/pidi)**, the PDF reader.

**English** · [Español](README.es.md)

</div>

**[Download for Windows](https://github.com/reiterstahl/fiu/releases/latest)** · 64-bit, no administrator needed

> The installer is not code-signed, so SmartScreen may show a warning. It is built on GitHub, from this code.

## The goal

**To build the most reliable file copier in the world.**

It is a goal, not a claim. We will only say it once tests that anyone can repeat prove it: pulled drives, full disks, sudden shutdowns and altered files.

Speed comes second, and it is measured honestly: from the moment you give the order until you can use your files, already checked.

## The rule

**If it puts a file at risk, it stays out.**

- Copy, check, resume, move. That's all.
- No accounts, no cloud, no ads.
- When in doubt, Fiu keeps both copies and tells you.
- Nothing is called "verified" unless it was read back and compared.

## What it has to guarantee

These are the promises the design is built around. Each one gets checked off when a test proves it.

- [x] **Never half a file.** With checking on, as it comes, a file gets its final name only when it is complete and compared. Until then it has a temporary one.
- [x] **Never overwrites on its own.** If something with that name already exists, it stays as it was and Fiu reports it, even if it appeared during the copy.
- [x] **The original is not touched** while copying.
- [x] **Checked with BLAKE3.** The copy is read back from the drive and compared with the original.
- [x] **Picks up where it left off** after a shutdown or an unplugged drive, without repeating what was already confirmed.
- [x] **Knows your drives.** If Windows gives the same letter to another drive, Fiu waits for the right one.
- [x] **Moving deletes last.** The original goes only after everything has arrived, checked and safely written.
- [x] **Does not get stuck on a failing disk.** What cannot be read is skipped and reported, and the rest goes on.
- [x] **Clear errors.** Which file, at what point and why.

## Status

**It has a small window.** You drag files or folders, choose where they go and watch the speed drawn in the background. You can pause, postpone and decide what to do with what already exists. A double click shows the files: the ones in progress, the ones that failed, to try them again, and the whole list, to search it and take out what you did not mean to copy, even if it is already halfway. Taking something out never deletes the original. A copy to a drive that is busy waits in line, in sight, and one to another drive starts at once. When everything goes well it closes by itself, and you can turn that off. You choose the colors, with a solid black theme for OLED screens.

It also moves. Inside one drive it is immediate. Between two drives it copies everything, checks it, and only then deletes the originals. If something did not arrive well, it deletes none.

It can also do the copying of Explorer, and the moving between drives: you copy or cut and paste, or drag, as always, and Fiu does it. You choose when installing it, and can change it in its menu. Moving inside one drive, duplicating in the same folder and whatever needs an administrator stay with Windows.

It has been tried on real computers, with internal drives and a USB SSD, and on virtual ones with thousands of random interruptions. A shared folder on another computer still has to be tried.

It also works from the command line:

```powershell
fiu copy D:\Videos\trip.mov E:\Backup\trip.mov
fiu copy D:\Photos E:\Photos --jobs 4
fiu move D:\Videos\2025 E:\Videos\2025
```

Before giving a copy its final name, Fiu sends it to the drive, reads it back from there and compares it with the original. That takes time, above all with thousands of small files. `--verify none` skips it.

If the copy is cut short, `fiu resume` goes on with it, even if the drive comes back with another letter. You can also postpone it yourself: Fiu lets the drives go and keeps it as pending. Files of 16 MB or more go on from where they were, and what was already there is compared with the original again.

## Technology

| Technology | What it does here |
|---|---|
| [Rust](https://www.rust-lang.org) | The whole program, compiled to native code with no runtime or UI framework |
| Win32 `CopyFile2` | The copy engine, with progress and cancellation |
| Win32 and GDI | The window, drawn by Fiu |
| [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | Checking that the copy matches the original |

## Project layout

| Folder | Contents |
|---|---|
| `crates/core` | The copy engine |
| `crates/fiu` | The command line |
| `crates/window` | The window |
| `crates/shell` | The extension that hands Explorer's copies over to Fiu |
| `crates/lab` | The test bench: faults on demand and virtual disks. Never shipped |
| `installer` | The installer |
| `arte` | Logo, animation and icon |
| `tools` | Check scripts |
| `docs` | In Spanish: the [plan](docs/plan.md) and the [original brief](docs/prompt-semilla.md) |

The code and its comments are written in English.

## Build

To check the code you only need Linux and Docker:

```bash
tools/check.sh   # format, lints for Windows and the tests that don't need it
```

The installer, with whatever is built:

```bash
tools/installer.sh folder-with-the-programs
```

The tests that count run on real Windows. These create virtual disks, fill them, unplug them and delete them. They need a console opened as administrator:

```powershell
$env:FIU_LAB = 1
cargo test -p fiu-lab -- --ignored --test-threads=1
```

## Roadmap

- [x] Foundations and a test bench on real Windows
- [x] Safe local copy, from the command line
- [x] Verification that reads from the drive, not from memory
- [x] Resume after an interruption
- [x] USB drives, and a comparison with other copiers
- [ ] A shared folder on another computer
- [x] The window: drag, watch, pause
- [x] Move
- [x] Explorer integration
- [x] First public version

## License

Fiu is free software under the [GPL-3.0](LICENSE): you can use, study, share and modify it. If you distribute your own version, you must share its source code under the same license.
