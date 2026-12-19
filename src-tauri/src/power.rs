//! Power plan Windows via `powercfg`, plus utilitas kecil jaringan.

use serde::Serialize;

use crate::win::hidden_command;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

fn is_guid(s: &str) -> bool {
    s.len() == 36
        && s.chars().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Parse keluaran `powercfg /list`. Format barisnya tidak tergantung bahasa:
/// `<label>: <GUID>  (<nama>) [*]`.
pub fn list() -> Result<Vec<Plan>, String> {
    let out = hidden_command("powercfg").arg("/list").output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut plans = Vec::new();
    for line in text.lines() {
        let Some(guid) = line.split_whitespace().find(|w| is_guid(w)) else { continue };
        let name = match (line.find('('), line.rfind(')')) {
            (Some(a), Some(b)) if b > a => line[a + 1..b].trim().to_string(),
            _ => guid.to_string(),
        };
        plans.push(Plan { guid: guid.to_string(), name, active: line.trim_end().ends_with('*') });
    }
    Ok(plans)
}

pub fn set(guid: &str) -> Result<(), String> {
    if !is_guid(guid) {
        return Err("ERR_INVALID".into());
    }
    let st = hidden_command("powercfg").args(["/setactive", guid]).status().map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err("ERR_POWERCFG".into()) }
}

pub fn flush_dns() -> Result<(), String> {
    let st = hidden_command("ipconfig").arg("/flushdns").status().map_err(|e| e.to_string())?;
    if st.success() { Ok(()) } else { Err("ERR_DNS".into()) }
}
