<div align="center">

<img src="app-icon.svg" width="96" alt="PC Manager" />

# PC Manager

**Asisten performa Windows yang ringan: pantau, diagnosa, dan jinakkan aplikasi rakus RAM sebelum laptop terasa lag.**

<p>
  <img src="https://img.shields.io/badge/Tauri-2-24C8DB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/Rust-2024-B7410E?style=flat-square&logo=rust&logoColor=white" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows11&logoColor=white" alt="Windows 10 | 11" />
  <img src="https://img.shields.io/badge/installer-1.9%20MB-2EA44F?style=flat-square" alt="Installer 1.9 MB" />
  <img src="https://img.shields.io/github/v/release/IrfanMaulana00/pc-manager?style=flat-square&label=versi&color=6E56CF" alt="Versi terbaru" />
  <img src="https://img.shields.io/github/actions/workflow/status/IrfanMaulana00/pc-manager/ci.yml?branch=main&style=flat-square&label=build" alt="Status build" />
</p>

<p>
  <a href="https://github.com/IrfanMaulana00/pc-manager/releases/latest">
    <img src="https://img.shields.io/github/v/release/IrfanMaulana00/pc-manager?style=for-the-badge&logo=windows11&logoColor=white&color=0078D4&label=Unduh%20untuk%20Windows" alt="Unduh untuk Windows" />
  </a>
  <br />
  <sub><a href="https://github.com/IrfanMaulana00/pc-manager/releases">Semua rilis</a></sub>
</p>

<p>
  <a href="README.en.md">English</a> · <b>Bahasa Indonesia</b>
</p>

<p>
  <a href="#-fitur">Fitur</a> ·
  <a href="#-tampilan">Tampilan</a> ·
  <a href="#-cara-kerja">Cara kerja</a> ·
  <a href="#-mulai-cepat">Mulai cepat</a> ·
  <a href="#-faq">FAQ</a>
</p>

<img src="docs/screenshots/overview.png" alt="Ringkasan PC Manager" width="900" />

</div>

---

## ✨ Kenapa PC Manager?

Task Manager menunjukkan *apa* yang sedang terjadi. PC Manager menjawab **kenapa tadi lemot**,
lalu membantu mencegahnya terulang. Semuanya tanpa membebani laptop yang ingin Anda selamatkan.

<table>
  <tr>
    <td align="center" width="25%"><h3>1.9 MB</h3>ukuran installer</td>
    <td align="center" width="25%"><h3>± 11 MB</h3>RAM saat berjalan di tray</td>
    <td align="center" width="25%"><h3>± 28 detik</h3>memindai 3,3 juta file lewat MFT</td>
    <td align="center" width="25%"><h3>0</h3>telemetri: semua data tetap di PC</td>
  </tr>
</table>

- 🪶 **Ringan sejak desain.** Backend Rust native, UI HTML/CSS/JS tanpa framework. Saat jendela
  ditutup, WebView ikut dihancurkan sehingga yang tersisa hanya proses Rust kecil.
- 🧠 **Paham cara Windows bekerja.** Mengukur tekanan memori (RAM tersedia, commit, laju paging),
  bukan sekadar persentase RAM yang sering menyesatkan.
- 🛡️ **Aman secara default.** Proses inti Windows tidak pernah ditutup otomatis, file dihapus ke
  Recycle Bin, dan folder sistem dilindungi.
- 🌏 **Dua bahasa, tiga tema.** Indonesia/English, serta Terang/Gelap/Ikuti sistem, bisa diganti langsung dari bar atas.

---

## 🚀 Fitur

### 📊 Monitoring real-time
CPU (total & per thread), RAM, GPU, jaringan, disk I/O, baterai, dan uptime dalam satu layar
tanpa scroll. Skor **Kesehatan Sistem** merangkum semuanya menjadi satu angka dan daftar hal yang
perlu dicek.

### 🛡️ RAM Guard
Pasang batas RAM per aplikasi, misalnya `chrome.exe` maksimal 2 GB. Saat batas terlewati, Guard
bertindak bertahap: **Trim → Efisiensi → tutup tab terbesar**, tanpa pernah mematikan proses
utama aplikasi. Optimasi otomatis seluruh sistem aktif saat RAM ≥ 85%.

### ⚙️ Manajer proses yang menjelaskan dirinya
Proses dikelompokkan per aplikasi lengkap dengan kolom CPU, memori, dan disk. Ada **penjelasan
singkat untuk ± 80 proses umum**, jadi Anda tahu apa itu `MsMpEng.exe` atau `dwm.exe` sebelum
menutupnya. Proses sistem diberi tanda 🛡 dan meminta konfirmasi tambahan.

### 🩺 Diagnosa "kenapa tadi lemot?"
| Modul | Yang dijawab |
|---|---|
| **Tekanan memori** | Apakah RAM benar-benar habis? Dilihat dari RAM tersedia, commit, pagefile, dan laju paging |
| **Riwayat lonjakan** | CPU/disk ≥ 90% atau memori kritis ≥ 5 detik, CPU di-throttle, aplikasi macet, **beserta aplikasi penyebabnya**. Tetap mencatat saat di tray |
| **Kecepatan CPU** | Kecepatan vs dasar, batas performa, suhu, mode daya Windows, dan penyebab throttle (panas / baterai / mode daya). Turbo boost tidak dianggap throttle |
| **Kesehatan baterai** | Kapasitas sekarang vs desain, jumlah siklus, perkiraan waktu pakai |
| **Kebocoran memori** | Aplikasi yang memori privatnya naik terus ≥ 30 menit (regresi linear) |

### 🧹 Pembersih & ⚡ Analisis ruang kilat
- **Pembersihan cepat:** temp, crash dump, cache shader/browser, cache Windows Update, Recycle Bin.
- **Analisis ruang:** telusuri folder terbesar, file ≥ 100 MB, dan saran hemat ruang (node_modules,
  cache npm/pip/Gradle/Cargo, hiberfil, WinSxS, Downloads).
- **Mode kilat (MFT):** saat berjalan sebagai Administrator, PC Manager membaca *Master File Table*
  NTFS secara langsung, tidak menelusuri folder satu per satu.

  | Metode | Drive C: (3,3 juta file) | Catatan |
  |---|---|---|
  | Penelusuran folder | ± 4,5 menit | Tanpa admin; hasil parsial tampil langsung saat memindai |
  | **MFT** | **± 28 detik** | Butuh admin; hardlink dihitung sekali, folder terkunci ikut terbaca |

### 🎯 Mode fokus
Satu klik untuk kerja berat: aplikasi latar masuk mode Efisiensi dan di-trim, lalu mode daya
Windows diubah ke Performa terbaik. Semuanya **dipulihkan otomatis** saat dimatikan atau saat aplikasi keluar.

### 🧊 Deteksi aplikasi macet
Banner "tidak merespons" dengan pilihan **Tutup paksa** atau **Tunggu**, plus notifikasi kalau
macet ≥ 15 detik. Jendela "hantu" milik Windows dan proses sistem (mis. `dwm.exe`) tidak pernah dilaporkan.

### 🔔 Lainnya
- **Pengingat restart** saat Windows menyala lebih dari 7 hari.
- **Startup manager** untuk mematikan aplikasi yang ikut jalan saat Windows menyala.
- **Tray icon:** tutup jendela dan Guard tetap bekerja di latar belakang.

---

## 🖼️ Tampilan

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/processes.png" alt="Halaman Proses (gelap)" /></td>
    <td width="50%"><img src="docs/screenshots/diagnostics-light.png" alt="Halaman Diagnosa (terang)" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Proses</b>: dikelompokkan per aplikasi, lengkap dengan penjelasan</sub></td>
    <td align="center"><sub><b>Diagnosa</b>: tekanan memori, riwayat lonjakan, kecepatan CPU</sub></td>
  </tr>
</table>

---

## 🔍 Cara kerja

### RAM Guard

Windows tidak punya "batas keras" yang aman untuk aplikasi multi-proses seperti browser, karena
batas commit justru membuat tab crash acak. Karena itu Guard bertindak **bertahap** saat sebuah
aplikasi melewati batas selama 2 sampel berturut-turut:

```mermaid
flowchart LR
    A[Aplikasi melewati batas<br/>2 sampel berturut-turut] --> B{Aksi yang dipilih}
    B --> C[Trim<br/>lepas RAM fisik]
    B --> D[Trim + Efisiensi<br/>EcoQoS untuk proses anak]
    B --> E[Tutup proses anak<br/>terbesar]
    B --> F[Notifikasi saja]
    C & D & E & F --> G[Cooldown 20–30 dtk]
```

| Aksi | Efek |
|---|---|
| **Trim** | `EmptyWorkingSet` ke semua proses aplikasi: RAM fisik dilepas ke standby, aplikasi tetap jalan |
| **Trim + Efisiensi** | Trim, ditambah EcoQoS & prioritas Idle untuk proses anak (tab, ekstensi). Proses utama tidak diperlambat |
| **Tutup proses terbesar** | Menutup proses anak terbesar (di browser = satu tab "Aw, Snap"). Proses utama tidak pernah ditutup |
| **Notifikasi saja** | Hanya notifikasi Windows |

Optimasi otomatis seluruh sistem (default: RAM ≥ 85%) men-trim aplikasi latar belakang, kecuali
jendela yang sedang aktif.

### Scan MFT

Di mode Admin, volume (`\\.\C:`) dibuka langsung dan seluruh record MFT dibaca berurutan dalam
blok 4 MB. Nama, ukuran, dan relasi induk–anak lalu disusun ulang menjadi pohon folder di memori.
Kalau MFT tidak bisa dibaca (bukan NTFS, tanpa admin, atau error), PC Manager otomatis kembali ke
penelusuran folder paralel.

---

## 🏁 Mulai cepat

### Pakai langsung
1. Buka **[rilis terbaru](https://github.com/IrfanMaulana00/pc-manager/releases/latest)** dan unduh `PC-Manager_<versi>_x64-setup.exe` (± 2 MB) di bagian *Assets*.
2. Jalankan installer, lalu buka **PC Manager** dari menu Start.

> [!NOTE]
> Installer belum ditandatangani, jadi Windows SmartScreen bisa menampilkan *"Windows protected your PC"*.
> Klik **More info → Run anyway** untuk melanjutkan.

### Build dari source

#### Kebutuhan
- Windows 10/11 (WebView2 sudah bawaan di Windows 11)
- [Rust stable](https://rustup.rs), Visual Studio Build Tools (C++), dan Node.js

#### Build & jalankan

```powershell
npm install
npm run dev      # mode pengembangan
npm run build    # installer → src-tauri\target\release\bundle\nsis\
```

> [!TIP]
> Jalankan PC Manager sebagai **Administrator** (Pengaturan → *Jalankan sebagai Admin*, atau tombol **Mode kilat** di
> Analisis ruang) untuk mengaktifkan scan MFT, serta men-trim atau mengakhiri layanan sistem dan aplikasi yang berjalan sebagai admin.

### Rilis versi baru

Build dan rilis berjalan otomatis lewat GitHub Actions:

| Workflow | Pemicu | Hasil |
|---|---|---|
| [CI](.github/workflows/ci.yml) | Push / PR ke `main` | Test + build installer, diunggah sebagai *artifact* (14 hari) |
| [Release](.github/workflows/release.yml) | Push tag `v*` | Test + build, lalu publish installer ke [GitHub Releases](https://github.com/IrfanMaulana00/pc-manager/releases) |

```powershell
npm run bump -- 0.2.0              # ubah versi di package.json, Cargo.toml, Cargo.lock, tauri.conf.json
git commit -am "Release v0.2.0"
git tag v0.2.0
git push origin main v0.2.0        # memicu workflow Release
```

Workflow menolak tag yang tidak cocok dengan versi aplikasi, jadi selalu jalankan `npm run bump` dulu.

---

## 🗂️ Struktur proyek

```text
pc-manager/
├─ src/                   UI (HTML/CSS/JS tanpa framework)
│  ├─ app.js              logika halaman & render
│  ├─ i18n.js             teks Indonesia / English
│  └─ procinfo.js         penjelasan ± 80 proses umum
└─ src-tauri/src/         backend Rust
   ├─ monitor.rs          snapshot CPU/RAM/GPU/disk/jaringan
   ├─ guard.rs            RAM Guard & optimasi otomatis
   ├─ events.rs           perekam riwayat lonjakan
   ├─ leaks.rs            deteksi kebocoran memori
   ├─ focus.rs            mode fokus
   ├─ space.rs · mft.rs   analisis ruang (penelusuran & MFT)
   ├─ cleaner.rs          pembersih
   ├─ startup.rs          startup manager
   └─ win.rs · pdh.rs     pembungkus Win32 & Performance Counters
```

### Data & pengaturan

| File | Lokasi | Isi |
|---|---|---|
| `settings.json` | `%APPDATA%\com.pcmanager.desktop\` | Aturan Guard, bahasa, tema |
| `events.json` | folder yang sama | Riwayat lonjakan (maks. 200 kejadian) |

Backend hanya mengirim kode error (`ERR_xxx`) dan data terstruktur, jadi semua teks UI ikut
bahasa yang dipilih.

---

## ❓ FAQ

<details>
<summary><b>RAM terpakai 80%, apakah itu buruk?</b></summary>

Belum tentu. Windows sengaja memakai RAM kosong sebagai cache. Lag baru terasa saat RAM
tersedia menipis **dan** laju paging tinggi. Halaman Diagnosa menampilkan keduanya.
</details>

<details>
<summary><b>Apa yang terjadi kalau saya men-Trim Chrome?</b></summary>

Halaman memori yang jarang dipakai dipindah dari RAM fisik ke standby list. Chrome tetap berjalan
normal; tab yang lama tidak dibuka mungkin butuh sepersekian detik lebih lama saat diakses lagi.
</details>

<details>
<summary><b>Kenapa ukuran folder di scan MFT berbeda dari penelusuran biasa?</b></summary>

MFT menghitung file hardlink sekali saja, sedangkan penelusuran folder menghitungnya di setiap
lokasi. Folder Windows, objek git, dan folder `target` Cargo banyak memakai hardlink. Selain itu,
MFT juga membaca folder yang biasanya ditolak aksesnya.
</details>

<details>
<summary><b>Apakah aman menghapus saran di Analisis ruang?</b></summary>

Semua penghapusan masuk ke Recycle Bin, sehingga masih bisa dipulihkan. Folder sistem, folder
utama pengguna, dan file `$` di root drive dilindungi dan tidak bisa dihapus dari aplikasi.
</details>

<details>
<summary><b>Apakah PC Manager mengirim data ke internet?</b></summary>

Tidak. Semua pemantauan dan riwayat diproses dan disimpan secara lokal.
</details>

---

<div align="center">
<sub>Dibuat dengan Rust 🦀 dan Tauri, untuk laptop yang ingin tetap ngebut.</sub>
</div>
