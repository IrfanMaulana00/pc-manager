//! Daftar & aktif/nonaktif aplikasi startup, dengan mekanisme yang sama seperti
//! Task Manager (kunci StartupApproved), jadi entri aslinya tidak dihapus.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RegType};
use winreg::types::FromRegValue;
use winreg::{HKEY, RegKey, RegValue};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const SELF_NAME: &str = "PCManager";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    pub command: String,
    /// hkcu_run | hklm_run | hklm_run32 | user_folder | common_folder
    pub source: String,
    pub all_users: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy)]
enum Src {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    MachineFolder,
}

impl Src {
    const ALL: [Src; 5] = [Src::UserRun, Src::MachineRun, Src::MachineRun32, Src::UserFolder, Src::MachineFolder];

    fn tag(self) -> &'static str {
        match self {
            Src::UserRun => "hkcu_run",
            Src::MachineRun => "hklm_run",
            Src::MachineRun32 => "hklm_run32",
            Src::UserFolder => "user_folder",
            Src::MachineFolder => "common_folder",
        }
    }
    fn from_tag(t: &str) -> Option<Src> {
        Src::ALL.into_iter().find(|s| s.tag() == t)
    }
    fn hive(self) -> HKEY {
        match self {
            Src::UserRun | Src::UserFolder => HKEY_CURRENT_USER,
            _ => HKEY_LOCAL_MACHINE,
        }
    }
    fn machine(self) -> bool {
        !matches!(self, Src::UserRun | Src::UserFolder)
    }
    fn approved_sub(self) -> &'static str {
        match self {
            Src::UserRun | Src::MachineRun => "Run",
            Src::MachineRun32 => "Run32",
            Src::UserFolder | Src::MachineFolder => "StartupFolder",
        }
    }
    fn folder(self) -> Option<PathBuf> {
        let base = match self {
            Src::UserFolder => std::env::var_os("APPDATA")?,
            Src::MachineFolder => std::env::var_os("ProgramData")?,
            _ => return None,
        };
        Some(PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }
}

fn is_enabled(src: Src, name: &str) -> bool {
    RegKey::predef(src.hive())
        .open_subkey(format!(r"{APPROVED}\{}", src.approved_sub()))
        .and_then(|k| k.get_raw_value(name))
        .map(|v| v.bytes.first().is_none_or(|b| b & 1 == 0))
        .unwrap_or(true)
}

pub fn list() -> Vec<Item> {
    let mut out = Vec::new();
    for src in Src::ALL {
        let entries: Vec<(String, String)> = match src.folder() {
            Some(dir) => std::fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            (!n.eq_ignore_ascii_case("desktop.ini")).then(|| (n, e.path().to_string_lossy().into_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            None => {
                let path = if matches!(src, Src::MachineRun32) { RUN32 } else { RUN };
                RegKey::predef(src.hive())
                    .open_subkey(path)
                    .map(|k| {
                        k.enum_values()
                            .flatten()
                            .filter(|(n, _)| !n.is_empty())
                            .map(|(n, v)| {
                                let cmd = String::from_reg_value(&v).unwrap_or_default();
                                (n, cmd)
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
        };
        for (name, command) in entries {
            out.push(Item {
                id: format!("{}|{}", src.tag(), name),
                enabled: is_enabled(src, &name),
                name: name.trim_end_matches(".lnk").to_string(),
                command,
                source: src.tag().into(),
                all_users: src.machine(),
            });
        }
    }
    out.sort_by_key(|i| i.name.to_lowercase());
    out
}

/// FILETIME sekarang (100ns sejak 1601), sama dengan yang ditulis Task Manager.
fn filetime_now() -> u64 {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64 / 100).unwrap_or(0);
    unix + 116_444_736_000_000_000
}

pub fn set(id: &str, enabled: bool) -> Result<(), String> {
    let (tag, raw_name) = id.split_once('|').ok_or("ERR_INVALID")?;
    let src = Src::from_tag(tag).ok_or("ERR_INVALID")?;
    let mut bytes = vec![if enabled { 2u8 } else { 3u8 }, 0, 0, 0];
    bytes.extend_from_slice(&if enabled { 0u64 } else { filetime_now() }.to_le_bytes());
    let (key, _) = RegKey::predef(src.hive())
        .create_subkey(format!(r"{APPROVED}\{}", src.approved_sub()))
        .map_err(|e| perm_err(e, src))?;
    key.set_raw_value(raw_name, &RegValue { bytes: bytes.into(), vtype: RegType::REG_BINARY })
        .map_err(|e| perm_err(e, src))
}

fn perm_err(e: std::io::Error, src: Src) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied && src.machine() {
        "ERR_NEED_ADMIN".into()
    } else {
        e.to_string()
    }
}

/// Daftarkan/hapus PC Manager sendiri dari startup (HKCU Run, mulai diam di tray).
pub fn set_self(enabled: bool) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        key.set_value(SELF_NAME, &format!("\"{}\" --minimized", exe.display())).map_err(|e| e.to_string())?;
        // Pastikan tidak tercatat "disabled" dari sebelumnya.
        let _ = set(&format!("hkcu_run|{SELF_NAME}"), true);
        Ok(())
    } else {
        match key.delete_value(SELF_NAME) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}
