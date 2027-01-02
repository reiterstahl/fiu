<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="arte/fiu-animado-fondo-oscuro.svg">
  <img src="arte/fiu-animado.svg" width="288" alt="Fiu">
</picture>

**Drag it. Fiu. It's there, and it's intact.**

A simple file copier for Windows with one obsession: that your files arrive *whole*.

[![Rust](https://img.shields.io/badge/Rust-2024-FF4F2E?style=flat-square&labelColor=343840&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Windows 10 or later](https://img.shields.io/badge/Windows-10%20%7C%2011-FF4F2E?style=flat-square&labelColor=343840)](https://github.com/reiterstahl/fiu/releases/latest)
[![BLAKE3](https://img.shields.io/badge/Checked%20with-BLAKE3-FF4F2E?style=flat-square&labelColor=343840)](https://github.com/BLAKE3-team/BLAKE3)
[![Latest release](https://img.shields.io/github/v/release/reiterstahl/fiu?style=flat-square&label=Release&color=FF4F2E&labelColor=343840)](https://github.com/reiterstahl/fiu/releases/latest)
[![License GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-FF4F2E?style=flat-square&labelColor=343840)](LICENSE)

Sibling of **[Zas](https://github.com/reiterstahl/zas)**, the image viewer, **[Pidi](https://github.com/reiterstahl/pidi)**, the PDF reader, and **[Mausi](https://github.com/reiterstahl/mausi)**, which keeps the cursor at the same height between monitors.

**[⬇ Download Fiu 1.1.3 for Windows (.exe)](https://github.com/reiterstahl/fiu/releases/download/v1.1.3/Instalar-Fiu-1.1.3.exe)**

**[fiu.centeran.com](https://fiu.centeran.com/)** · [All versions](https://github.com/reiterstahl/fiu/releases)

**English** · [Español](README.es.md)

</div>

![Fiu copying three videos, and then reading them back to check them, in green](docs/img/window-en.png)

## Website

**[fiu.centeran.com](https://fiu.centeran.com/)** shows what Fiu does as you scroll. It is available in English and Spanish.

[![Fiu website: fiu.centeran.com](docs/img/site-en.jpg)](https://fiu.centeran.com/)

## The goal

**To build the most reliable file copier in the world.**

It is a goal, not a claim. We will only say it once tests that anyone can repeat prove it: pulled drives, full disks, sudden shutdowns and altered files. [What has been tested so far](#how-we-test-it) and [what is still missing](#known-limits) are both below.

Speed comes second, and it is measured honestly: from the moment you give the order until you can use your files, already checked.

## The rule

**If it puts a file at risk, it stays out.**

- Copy, check, resume, move. That's all.
- No accounts, no cloud, no ads.
- When in doubt, Fiu keeps both copies and tells you.
- Nothing is called "verified" unless it was read back and compared.

## What it guarantees

These are the promises the design is built around. Each one was checked off when a test proved it.

- [x] **Never half a file.** With checking on, as it comes, a file gets its final name only when it is complete and compared. Until then it has a temporary one.
- [x] **Never overwrites on its own.** If something with that name already exists, it stays as it was until you decide, even if it appeared during the copy.
- [x] **The original is not touched** while copying.
- [x] **Checked against the original.** The copy is read back from the drive, not from memory, and compared.
- [x] **Picks up where it left off** after a shutdown or an unplugged drive.
- [x] **Knows your drives.** If Windows gives the same letter to another drive, Fiu waits for the right one.
- [x] **Moving deletes last.** The originals go only after everything has arrived, checked and safely written.
- [x] **Does not get stuck on a failing disk.** What cannot be read is skipped and reported, and the rest goes on.
- [x] **Clear errors.** Which file, at what point and why.

## Features

### Copying

- **Every file is checked**, and what is already checked turns green. You can turn checking off in the menu.
- **Drag, paste or choose:** drop files on the window, paste them with <kbd>Ctrl</kbd>+<kbd>V</kbd>, pick them from the menu or use **Send to** in Explorer.
- **The speed, drawn in the background**, with how much is left and how long it should take.
- **Dates, attributes and additional data travel too.** NTFS lets a file carry hidden extra data. Fiu copies it and compares it, and tells you when the destination drive cannot keep it.
- **It keeps the computer awake** while it copies. The screen can still turn off.
- **It closes by itself** two seconds after everything went well, unless you turn that off. If something failed, it stays open and tells you.

### When something already exists

Fiu shows both files side by side, with their picture, date and size, and says which one is newer and which one is larger. You can skip it, replace it or keep both, and apply the same answer to the rest. The other files keep copying while you decide.

![Fiu comparing two versions of the same photo, with the options to skip, replace or keep both](docs/img/exists-en.png)

- **Replacing is careful:** the file that was there goes only once the new one has arrived and been checked.
- **Keeping both** saves the new one as `photo (2).jpg`, `photo-001.jpg` or `photo_001.jpg`, whichever you prefer.

### The list of files

Double-click the window, or click **Files**, to see what is being copied, what failed and the whole list. You can search it, open its folders and take out what you did not mean to copy, even if it is already halfway, or put it back. Taking something out never deletes the original.

![The list of files of a copy, with a search box and the progress of each file](docs/img/files-en.png)

### Several copies

A copy to a drive that is busy waits in line, in sight. One to another drive starts at once. Each copy has its own buttons in the same window, and **Start now** skips the line.

![Two copies running at once and a third one in line](docs/img/queue-en.png)

### Pausing, postponing and resuming

- **Pause** stops for a moment.
- **Postpone** lets the drives go, so you can unplug them or turn the computer off, and keeps the copy as pending.
- **If the power goes out or a drive is unplugged,** Fiu offers to go on from where it was. If you plug the drive back in while the window is open, it goes on by itself, even with another letter.
- **Large files continue from the middle.** From 16 MB up they do not start over, and what was already there is compared with the original again.

### Moving

- **Inside one drive** it is immediate: only the names change.
- **Between two drives** Fiu always verifies the copy first. A copy failure or unresolved conflict stops deletion. Links and files you skipped stay behind. During cleanup Fiu checks each pair again. If a file has changed or the destination cannot keep its additional data, that original stays. Other originals may already have been removed.

### Explorer

If you want, Fiu does Explorer's copies: you copy or cut and paste, or drag, as always. You choose it when installing, and can change it in the menu. If a copy is very short, the window does not even show up.

Some things stay with Windows: moving inside one drive, duplicating in the same folder, folders that need an administrator, and items that are not in a folder of a drive, such as a phone or what is inside a ZIP file. If Fiu cannot open for some reason, Windows makes the copy.

### Failing disks

A damaged disk can leave a program waiting forever. Fiu skips what it cannot read, tells you which files they were and goes on. **Stop** answers in a few seconds even if the disk does not. Afterwards you can try again one file or all of them, or copy the list of problems.

### Cloud files

Fiu recognizes the files that OneDrive keeps only in the cloud, says how much is left to download, shows the progress and can stop at any moment.

### Your colors

Light, dark, solid black for OLED screens, or the same as Windows. There are eight accent colors, and an optional thin edge.

## Install

Requires 64-bit Windows 10 or later.

1. Download [`Instalar-Fiu-1.1.3.exe`](https://github.com/reiterstahl/fiu/releases/download/v1.1.3/Instalar-Fiu-1.1.3.exe) and run it. It installs for your user only and does not ask for administrator rights.
2. On the last page, choose whether Fiu should handle copies in Explorer. The box is unchecked on a new installation. Updates keep your previous choice.

To update, install the new version over the old one. There is no need to restart.

The installer is not code-signed, so Windows SmartScreen may show a warning. It is built on GitHub, from this code, and you can compare it with the `SHA256SUMS.txt` file of each [release](https://github.com/reiterstahl/fiu/releases):

```powershell
Get-FileHash .\Instalar-Fiu-1.1.3.exe
```

Versions after 1.0.0 also carry a signed record of the code and the run they came from. You can check it with [GitHub CLI](https://cli.github.com), as shown here for 1.1.3.

```powershell
gh attestation verify .\Instalar-Fiu-1.1.3.exe --repo reiterstahl/fiu --source-ref refs/tags/v1.1.3
```

`Instalar-Fiu-1.1.3.exe /S` installs it silently. That way it does not take over Explorer's copies: only a person can say yes to that.

Fiu follows your Windows language: Spanish, or English for any other.

If something does not work as it should, reports are welcome in [Issues](https://github.com/reiterstahl/fiu/issues).

## Privacy

Fiu does not collect or send any data, and has no code to connect to the Internet. It does not look for updates either. When you copy a file that is only in the cloud, Windows and OneDrive are the ones that download it.

It saves two things, both on your computer:

| What | Where | When it goes away |
|---|---|---|
| Your options | `HKCU\Software\Fiu`, in the registry | When you uninstall Fiu |
| Unfinished copies, with the paths of their files | `%LOCALAPPDATA%\Fiu` | Each one, when it finishes or you remove it from pending |

## Controls

| Action | Keyboard | Mouse |
|---|---|---|
| Copy something | <kbd>Ctrl</kbd>+<kbd>V</kbd> with files copied in Explorer | Drop it on the window |
| Move something | <kbd>Ctrl</kbd>+<kbd>V</kbd> with files cut in Explorer | Drop it while holding <kbd>Shift</kbd> |
| Pause or continue all copies | <kbd>Space</kbd> | **Pause** button |
| Go through the buttons | <kbd>Tab</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd>, and <kbd>Enter</kbd> to press one | |
| Back out of a question | <kbd>Esc</kbd> | |
| Show the files | | Double-click, or **Files** |
| Options | | Right-click, or **…** |

With the list of files open:

| Action | Keyboard |
|---|---|
| Search | <kbd>Ctrl</kbd>+<kbd>F</kbd> |
| Go through the list | <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>PgUp</kbd> <kbd>PgDn</kbd>, <kbd>Home</kbd> <kbd>End</kbd> |
| Open or close a folder | <kbd>→</kbd> / <kbd>←</kbd> |
| Choose several | <kbd>Shift</kbd> with the arrows or a click, <kbd>Ctrl</kbd> with a click |
| Choose all | <kbd>Ctrl</kbd>+<kbd>A</kbd> |
| Take out of the copy | <kbd>Delete</kbd> |

## Options

Right-click the window, or click **…**. They are remembered.

| Option | Choices | Default |
|---|---|---|
| Check the copies | On, off | On |
| Close when done, if everything went well | On, off | On |
| Copy and move with Fiu in Explorer | On, off | What you chose when installing |
| When keeping both | `(2)`, `-001`, `_001` | `(2)` |
| Theme | Like Windows, light, dark, OLED | Like Windows |
| Color | Ember, Tangerine, Lightning, Mint, Sky, Grape, Bubblegum, Frost | Ember |
| Edge | Thin, none | Thin |

## Command line

The installer also leaves `fiu.exe` in `%LOCALAPPDATA%\Programs\Fiu`. It uses the same engine as the window.

```powershell
fiu copy D:\Videos\trip.mov E:\Backup\trip.mov
fiu copy D:\Photos E:\Photos --jobs 4
fiu move D:\Videos\2025 E:\Videos\2025
fiu resume
```

| Command | What it does |
|---|---|
| `fiu copy <source> <destination>` | Copies a file or a folder. The destination is the exact final path |
| `fiu move <source> <destination>` | The same, and deletes the originals at the end |
| `fiu resume [<id>]` | Goes on with an unfinished copy, or lists them if there are several |
| `fiu forget <id>` | Drops one from that list. What it had copied stays |

| Option | What it does |
|---|---|
| `--jobs 1-32` | How many files at once when copying a folder. The default is 1 |
| `--verify none` | Skips the checking. Moving does not accept it |
| `--strict` | Return 1 for reported loss of additional streams, even if the main data arrived. Use it again on resume, e.g. `fiu resume 1234 --strict` |

This option changes the exit status only. Fiu excludes the browser mark (`Zone.Identifier`) from this warning. Permissions are still inherited from the destination folder.

It never overwrites: files that already exist stay as they are and are reported. The exit code is 0 if everything was copied, 1 if something was not, 2 if the arguments or paths are wrong, and 130 if it was cancelled.

## How it takes care of your files

1. **A temporary name first.** Each file is written as `.fiu-….tmp` next to its destination. Anything with a final name is whole.
2. **It reaches the drive before being checked.** Fiu asks Windows to send everything to the drive, and then reads it back with `FILE_FLAG_NO_BUFFERING`. Without that, Windows could answer from its own memory and the check would say nothing about the drive.
3. **During a fresh copy, the original is read once.** Files up to 1 MB are compared byte by byte with what was read. For larger ones, Fiu works out the BLAKE3 hash of the original while it is being copied, and compares it with that of the copy.
4. **The name is given without letting go.** Fiu checks the temporary file and renames it through the same open handle, without letting anyone else write to it in between. If a file with that name showed up at the last moment, Windows refuses the change and that file stays as it was.
5. **A journal that helps, but is never trusted blindly.** It records what has been confirmed, with a checksum on each entry, and is sent to the drive every five seconds. After a sudden shutdown, the last minute is compared again. Losing the journal only means reading more.
6. **Drives are known by their identity**, not by their letter.
7. **Disks are read by helpers that can be left behind.** If the source says nothing for 30 seconds, Fiu leaves that file and goes on with the next. If it is the destination, it waits two minutes and leaves the copy for later.
8. **Before deleting an original, it looks again.** When moving between drives, Fiu rereads both files, including supported named streams, before deleting each original. This extra pass can take time on large moves. It removes folders only if they are empty.
9. **Links are reported, not followed.** That way a copy never ends up somewhere you did not ask for.

### What makes it fast

- **Several files at once, only where it helps.** The window copies eight at a time between SSDs that Windows treats as fixed drives, and one at a time with hard drives, USB sticks, memory cards and network folders.
- **Large files overlap.** Between those SSDs, while one is being checked, the next one is already being written.
- **Small files in one go.** They are read, written, checked and named without reopening them. In our tests, that took them from 6.3 to 1.9 milliseconds each.

## How we test it

This is what Fiu has gone through, up to version 1.1.3:

| Test | What it checks | Result |
|---|---|---|
| Real Windows | Some 200 automatic tests on GitHub's Windows machines, with virtual NTFS, exFAT and FAT32 disks and a network folder of the same machine | All pass |
| Two hours of interruptions | Copies stopped, postponed, killed or left without a drive at random moments, and then resumed | 11,574 interruptions over 240,425 files and 561 GB: none lost or damaged |
| Sudden shutdowns | Windows brought down on purpose 21 times in a virtual machine, on NTFS and exFAT | No file was lost. They led us to a case on exFAT where names could be lost, now fixed and with its own test. This tests what Windows had in memory, not what the drive had in its own |
| Every step | The program is killed at each step of the engine, one by one | It never leaves half a file with a final name, and it can always resume |
| Faulty disks | A simulated disk with damaged areas, or that stops answering | Only what cannot be read is missing |
| Slow disks | A simulated disk that writes at about 11 MB/s and never stops answering | The copy ends, and Fiu does not say that the disk is not answering |
| Altered copies | A byte is changed between writing and checking | Always noticed, and the file never gets its name |
| Names that appear | Another program creates the same file at the last moment | It is never overwritten |
| Cloud files | A simulated cloud that uses the Windows mechanism, and a copy from a real OneDrive | Passes |
| A real PC | 165 GB per round, from an internal drive to a USB SSD | Everything arrived and was checked |
| Installer | Installs, updates with Explorer open and uninstalls | Passes |

The two-hour test was done with the code of 1.1.3. Other long tests did find errors, and each one was fixed before going on. The last one was also in 1.0.0 and 1.1.0: if you unplugged an exFAT drive right after moving a folder out of it, the folder could come back empty. No file was lost. The details, in Spanish, are in the [plan](docs/plan.md).

## Results

Seconds from giving the order until the program ends. Lower is better.

| Program | One 2 GB file | 5,000 files of 4 KB |
|---|---:|---:|
| **Fiu, checking** | **4.2 to 5.1** | **6.2** |
| FastCopy 5.12, checking | 6.7 | 10.4 |
| TeraCopy 4.0.5, checking | 6.6 | 10.5 |
| Fiu, without checking | 2.3 to 2.4 | 4.4 to 6.0 |
| FastCopy 5.12, without checking | 3.1 | 5.3 |
| TeraCopy 4.0.5, without checking | 3.7 | 7.4 |
| Robocopy, without checking | 2.0 to 3.0 | 2.1 |

**Read them with care:**

- They are only a first look, not a benchmark: one virtual machine with Windows 11 and four cores, inside the same disk, on December 29, 2026, before version 1.0.0. Each number is the median of three rounds, and there is a range where we measured more than once.
- With small files, Fiu and Robocopy copied eight at a time. One at a time, Fiu takes 10.7 seconds checking, and Robocopy takes 4.0 without checking.
- Robocopy is faster with small files, and it does not check them.
- Checking has a cost. On a real PC, with 165 GB to an external SSD, Fiu 0.0.13 took 241 seconds checking, and Robocopy 130 without checking. It was a single round of each.
- TeraCopy opens a window, which takes about a second.
- We make Fiu and we ran the test. You can repeat the comparison with Robocopy using [`tools/measure.ps1`](tools/measure.ps1). The [saved samples](docs/resultados) cover earlier runs with 256 MiB files. They do not reproduce this table. We did not keep the FastCopy and TeraCopy samples.

## Known limits

- **Shared folders on another computer** have not been tried yet. A network folder of the same computer has.
- **The memory inside the drive.** Fiu asks the drive to store everything before reading it back, but it cannot confirm that it did. We have not tried a real power cut yet. It matters more when moving, because afterwards the original is gone.
- **Without checking,** a power cut right after copying can lose what Windows had not written yet.
- **On exFAT,** a power cut at the exact moment of replacing a file can leave the drive without either of the two names. NTFS prevents it.
- **Permissions do not travel:** each copy takes those of the folder it arrives in.
- **Phones connected by cable** do not work with Fiu, because Windows does not treat them as drives. Their memory card, in a reader, does.
- **If the source is unplugged** in the middle of a large file, that file starts over. If it is the destination, it goes on from where it was.
- **A disk that is very slow but keeps answering** is not skipped.
- **Undo in Explorer** (<kbd>Ctrl</kbd>+<kbd>Z</kbd>) does not undo Fiu's copies, and a replaced file does not go to the Recycle Bin.
- **Screen readers** only get the state from the window title. The buttons work with the keyboard, but are not announced.

## Technology

| Technology | What it does here |
|---|---|
| [Rust](https://www.rust-lang.org) | The whole program, compiled to native code with no runtime or UI framework |
| [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | Checking that large copies match the original |
| [windows-rs](https://github.com/microsoft/windows-rs) | Direct access to the Windows API |
| Win32 `CopyFile2` | Copying files over 1 MB that are not for the engine below, with progress and pause |
| Fiu's own engine | Small files, those of 16 MB or more when they are checked, and the rest of a large one that was cut short |
| Win32 and GDI | The window, drawn by Fiu |
| COM | The extension that hands Explorer's copies over |
| [NSIS](https://nsis.sourceforge.io) | Installer |
| Docker and MinGW-w64 | Checking the code for Windows from Linux |
| GitHub Actions | Building and testing on real Windows |

BLAKE3 and windows-rs are its only direct dependencies when running. It is built with overflow checks on, and every `unsafe` block has to explain why it is safe, or the checks fail.

## Project layout

| Folder | Contents |
|---|---|
| `crates/core` | The copy engine, the journal and everything that talks to the drives |
| `crates/fiu` | The command line |
| `crates/window` | The window |
| `crates/shell` | The extension that hands Explorer's copies over to Fiu |
| `crates/lab` | The test bench: faults on demand and virtual disks. Never shipped |
| `installer` | Installer script |
| `arte` | Logo, animation and icon |
| `tools` | Scripts to check, package and measure |
| `docs` | In Spanish: the [plan](docs/plan.md), with how each part was tested, and the [measurements](docs/resultados) |

The code and its comments are written in English.

## Build

To check the code you only need Linux and Docker:

```bash
tools/check.sh   # format, lints for Windows and the tests that don't need it
```

To build it, on Windows with Rust:

```powershell
cargo build --release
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

The [tests workflow](.github/workflows/tests.yml) runs them on GitHub, and also builds the installer.

## Roadmap

- [x] Foundations and a test bench on real Windows
- [x] Safe local copy, from the command line
- [x] Verification that reads from the drive, not from memory
- [x] Resume after an interruption
- [x] USB drives, and a first comparison with other copiers
- [x] The window: drag, watch, pause
- [x] Move
- [x] Explorer integration
- [x] Damaged disks and cloud files
- [x] List of files, and several copies at once
- [x] [Website](https://fiu.centeran.com/)
- [x] First public version

**Next: what other copiers do and Fiu does not yet**

In this order, and each one only once its tests pass:

- [ ] **Checksum files.** Save the checksums of a copy in a file, and use it later to check that nothing has changed
- [ ] **Several destinations at once.** One copy to two or more drives, each one checked on its own
- [ ] **Files in use by another program.** Copy them from a Windows snapshot, only if you ask for it, because it needs administrator rights
- [ ] **A window you can resize.** Today Fiu decides its size
- [ ] **Linux.** The command line first, with verified copies. A first experimental version is the goal for February 2027 ([#49](https://github.com/reiterstahl/fiu/issues/49))
- [ ] **macOS.** The engine talks directly to Windows, so this one needs its own and will take the longest

**Still to be proven**

- [ ] A shared folder on another computer
- [ ] A real power cut, with a real drive
- [ ] Code signing
- [ ] A comparison with other copiers on real computers, that anyone can repeat

## License

Fiu is free software under the [GPL-3.0](LICENSE): you can use, study, share and modify it. If you distribute your own version, you must share its source code under the same license.
