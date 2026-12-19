<div align="center">

<img src="app-icon.svg" width="96" alt="PC Manager" />

# PC Manager

**A lightweight Windows performance companion: monitor, diagnose, and tame RAM-hungry apps before your laptop starts to lag.**

<p>
  <img src="https://img.shields.io/badge/Tauri-2-24C8DB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/Rust-2024-B7410E?style=flat-square&logo=rust&logoColor=white" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows11&logoColor=white" alt="Windows 10 | 11" />
  <img src="https://img.shields.io/badge/installer-1.9%20MB-2EA44F?style=flat-square" alt="Installer 1.9 MB" />
  <img src="https://img.shields.io/github/v/release/IrfanMaulana00/pc-manager?style=flat-square&label=version&color=6E56CF" alt="Latest version" />
  <img src="https://img.shields.io/github/actions/workflow/status/IrfanMaulana00/pc-manager/ci.yml?branch=main&style=flat-square&label=build" alt="Build status" />
</p>

<p>
  <a href="https://github.com/IrfanMaulana00/pc-manager/releases/latest">
    <img src="https://img.shields.io/github/v/release/IrfanMaulana00/pc-manager?style=for-the-badge&logo=windows11&logoColor=white&color=0078D4&label=Download%20for%20Windows" alt="Download for Windows" />
  </a>
  <br />
  <sub><a href="https://github.com/IrfanMaulana00/pc-manager/releases">All releases</a></sub>
</p>

<p>
  <b>English</b> · <a href="README.md">Bahasa Indonesia</a>
</p>

<p>
  <a href="#-features">Features</a> ·
  <a href="#-screenshots">Screenshots</a> ·
  <a href="#-how-it-works">How it works</a> ·
  <a href="#-quick-start">Quick start</a> ·
  <a href="#-faq">FAQ</a>
</p>

<img src="docs/screenshots/overview.png" alt="PC Manager overview" width="900" />

</div>

---

## ✨ Why PC Manager?

Task Manager shows you *what* is happening. PC Manager tells you **why your PC was slow a moment
ago** and helps keep it from happening again, without weighing down the laptop you are trying to rescue.

<table>
  <tr>
    <td align="center" width="25%"><h3>1.9 MB</h3>installer size</td>
    <td align="center" width="25%"><h3>~11 MB</h3>RAM while running in the tray</td>
    <td align="center" width="25%"><h3>~28 s</h3>to scan 3.3 million files via the MFT</td>
    <td align="center" width="25%"><h3>0</h3>telemetry: your data never leaves your PC</td>
  </tr>
</table>

- 🪶 **Lightweight by design.** A native Rust backend and a framework-free HTML/CSS/JS UI. When
  you close the window, the WebView is destroyed too, leaving only a tiny Rust process.
- 🧠 **Understands how Windows actually works.** It measures memory pressure (available RAM,
  commit, paging rate) instead of the often misleading RAM percentage.
- 🛡️ **Safe by default.** Core Windows processes are never closed automatically, deleted files go
  to the Recycle Bin, and system folders are protected.
- 🌏 **Two languages, three themes.** English/Indonesian, plus Light/Dark/Follow system, switchable
  straight from the top bar.

---

## 🚀 Features

### 📊 Real-time monitoring
CPU (total and per thread), RAM, GPU, network, disk I/O, battery, and uptime on a single screen
with no scrolling. A **System Health** score sums it all up in one number, along with a list of
things worth checking.

### 🛡️ RAM Guard
Set a RAM limit per app, for example `chrome.exe` at 2 GB max. When an app goes over its limit,
Guard steps in gradually, **Trim → Efficiency → close the largest tab**, and never kills the app's
main process. System-wide auto-optimization kicks in when RAM reaches 85%.

### ⚙️ A process manager that explains itself
Processes are grouped by app, with CPU, memory, and disk columns. **Short descriptions for ~80
common processes** tell you what `MsMpEng.exe` or `dwm.exe` is before you close it. System
processes are marked with 🛡 and require extra confirmation.

### 🩺 "Why was it slow?" diagnostics
| Module | What it answers |
|---|---|
| **Memory pressure** | Is RAM really running out? Based on available RAM, commit, pagefile, and paging rate |
| **Slowdown history** | CPU/disk ≥ 90% or critical memory for ≥ 5 seconds, CPU throttling, and frozen apps, **along with the apps that caused them**. Keeps recording while in the tray |
| **CPU speed** | Current vs. base speed, performance limit, temperature, Windows power mode, and the throttling cause (heat / battery / power mode). Turbo boost is not counted as throttling |
| **Battery health** | Current vs. design capacity, cycle count, estimated runtime |
| **Memory leaks** | Apps whose private memory keeps rising for ≥ 30 minutes (linear regression) |

### 🧹 Cleanup & ⚡ lightning-fast space analyzer
- **Quick cleanup:** temp files, crash dumps, shader/browser caches, Windows Update cache, Recycle Bin.
- **Space analyzer:** browse the largest folders and files ≥ 100 MB, with space-saving suggestions
  (node_modules, npm/pip/Gradle/Cargo caches, hiberfil, WinSxS, Downloads).
- **Fast mode (MFT):** when running as Administrator, PC Manager reads the NTFS *Master File Table*
  directly instead of walking folders one by one.

  | Method | Drive C: (3.3 million files) | Notes |
  |---|---|---|
  | Folder walk | ~4.5 minutes | No admin needed; partial results appear live while scanning |
  | **MFT** | **~28 seconds** | Requires admin; hardlinks are counted once, locked folders are included |

### 🎯 Focus mode
One click for heavy work: background apps switch to Efficiency mode and get trimmed, and the
Windows power mode switches to Best performance. Everything is **restored automatically** when you
turn it off or when the app exits.

### 🧊 Frozen app detection
A "not responding" banner with **Force close** or **Wait** options, plus a notification when an app
has been frozen for ≥ 15 seconds. Windows "ghost" windows and system processes (e.g. `dwm.exe`)
are never reported.

### 🔔 And more
- **Restart reminder** when Windows has been running for more than 7 days.
- **Startup manager** to disable apps that launch with Windows.
- **Tray icon:** close the window and Guard keeps working in the background.

---

## 🖼️ Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/processes.png" alt="Processes page (dark)" /></td>
    <td width="50%"><img src="docs/screenshots/diagnostics-light.png" alt="Diagnostics page (light)" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Processes</b>: grouped by app, with descriptions</sub></td>
    <td align="center"><sub><b>Diagnostics</b>: memory pressure, slowdown history, CPU speed</sub></td>
  </tr>
</table>

---

## 🔍 How it works

### RAM Guard

Windows has no safe "hard limit" for multi-process apps such as browsers. Commit limits just make
tabs crash at random. Guard therefore acts **gradually** once an app stays over its limit for 2
consecutive samples:

```mermaid
flowchart LR
    A[App exceeds its limit<br/>for 2 consecutive samples] --> B{Selected action}
    B --> C[Trim<br/>release physical RAM]
    B --> D[Trim + Efficiency<br/>EcoQoS for child processes]
    B --> E[Close largest<br/>child process]
    B --> F[Notify only]
    C & D & E & F --> G[20–30 s cooldown]
```

| Action | Effect |
|---|---|
| **Trim** | `EmptyWorkingSet` on every process of the app: physical RAM moves to standby, the app keeps running |
| **Trim + Efficiency** | Trim, plus EcoQoS and Idle priority for child processes (tabs, extensions). The main process is never slowed down |
| **Close largest process** | Closes the largest child process (in a browser, one "Aw, Snap" tab). The main process is never closed |
| **Notify only** | A Windows notification only |

System-wide auto-optimization (default: RAM ≥ 85%) trims background apps, except for the window
you are currently using.

### MFT scan

In Admin mode, the volume (`\\.\C:`) is opened directly and every MFT record is read sequentially
in 4 MB blocks. Names, sizes, and parent–child links are then rebuilt into a folder tree in memory.
If the MFT can't be read (not NTFS, no admin rights, or an error), PC Manager automatically falls
back to a parallel folder walk.

---

## 🏁 Quick start

### Just use it
1. Open the **[latest release](https://github.com/IrfanMaulana00/pc-manager/releases/latest)** and download `PC-Manager_<version>_x64-setup.exe` (~2 MB) from *Assets*.
2. Run the installer, then launch **PC Manager** from the Start menu.

> [!NOTE]
> The installer is not code-signed yet, so Windows SmartScreen may show *"Windows protected your PC"*.
> Click **More info → Run anyway** to continue.

### Build from source

#### Requirements
- Windows 10/11 (WebView2 ships with Windows 11)
- [Rust stable](https://rustup.rs), Visual Studio Build Tools (C++), and Node.js

#### Build & run

```powershell
npm install
npm run dev      # development mode
npm run build    # installer → src-tauri\target\release\bundle\nsis\
```

> [!TIP]
> Run PC Manager as **Administrator** (Settings → *Run as administrator*, or the **Fast mode**
> button in the space analyzer) to enable MFT scanning, and to trim or end system services and apps
> running as admin.

### Releasing a new version

Builds and releases run automatically on GitHub Actions:

| Workflow | Trigger | Result |
|---|---|---|
| [CI](.github/workflows/ci.yml) | Push / PR to `main` | Tests + installer build, uploaded as an *artifact* (14 days) |
| [Release](.github/workflows/release.yml) | Push a `v*` tag | Tests + build, then publishes the installer to [GitHub Releases](https://github.com/IrfanMaulana00/pc-manager/releases) |

```powershell
npm run bump -- 0.2.0              # sets the version in package.json, Cargo.toml, Cargo.lock, tauri.conf.json
git commit -am "Release v0.2.0"
git tag v0.2.0
git push origin main v0.2.0        # triggers the Release workflow
```

The workflow rejects a tag that doesn't match the app version, so always run `npm run bump` first.

---

## 🗂️ Project structure

```text
pc-manager/
├─ src/                   UI (framework-free HTML/CSS/JS)
│  ├─ app.js              page logic & rendering
│  ├─ i18n.js             Indonesian / English strings
│  └─ procinfo.js         descriptions of ~80 common processes
└─ src-tauri/src/         Rust backend
   ├─ monitor.rs          CPU/RAM/GPU/disk/network snapshots
   ├─ guard.rs            RAM Guard & auto-optimization
   ├─ events.rs           slowdown history recorder
   ├─ leaks.rs            memory leak detection
   ├─ focus.rs            focus mode
   ├─ space.rs · mft.rs   space analyzer (folder walk & MFT)
   ├─ cleaner.rs          cleanup
   ├─ startup.rs          startup manager
   └─ win.rs · pdh.rs     Win32 & Performance Counter wrappers
```

### Data & settings

| File | Location | Contents |
|---|---|---|
| `settings.json` | `%APPDATA%\com.pcmanager.desktop\` | Guard rules, language, theme |
| `events.json` | same folder | Slowdown history (up to 200 events) |

The backend only sends error codes (`ERR_xxx`) and structured data, so all UI text follows the
selected language.

---

## ❓ FAQ

<details>
<summary><b>My RAM is 80% used. Is that bad?</b></summary>

Not necessarily. Windows deliberately uses free RAM as cache. Lag only shows up when available
RAM runs low **and** the paging rate is high. The Diagnostics page shows both.
</details>

<details>
<summary><b>What happens when I trim Chrome?</b></summary>

Rarely used memory pages move from physical RAM to the standby list. Chrome keeps running
normally; a tab you haven't opened in a while may take a fraction of a second longer to come back.
</details>

<details>
<summary><b>Why do folder sizes differ between the MFT scan and a regular scan?</b></summary>

The MFT counts hardlinked files once, while a folder walk counts them in every location. The
Windows folder, git objects, and Cargo `target` folders use a lot of hardlinks. The MFT also reads
folders that normally deny access.
</details>

<details>
<summary><b>Is it safe to delete the space analyzer's suggestions?</b></summary>

Everything you delete goes to the Recycle Bin, so it can be restored. System folders, main user
folders, and `$` files at the drive root are protected and can't be deleted from the app.
</details>

<details>
<summary><b>Does PC Manager send any data to the internet?</b></summary>

No. All monitoring and history are processed and stored locally.
</details>

---

<div align="center">
<sub>Built with Rust 🦀 and Tauri, for laptops that want to stay fast.</sub>
</div>
