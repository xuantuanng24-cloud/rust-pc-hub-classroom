pub mod win_control;
pub mod wol;

use serde::{Deserialize, Serialize};
use std::net::UdpSocket;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub subnet: String,
    pub description: String,
    #[serde(default = "default_room_seats")]
    pub seats: u32,
}

fn default_room_seats() -> u32 {
    40
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineRecord {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub mac: String,
    pub room_id: String,
    pub os_user: String,
    pub note: String,
    pub last_seen: Option<String>,
    /// Seat number in the classroom layout (1..=seats). 0 = not assigned yet.
    #[serde(default)]
    pub seat: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub time: String,
    pub action: String,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub title: String,
    #[serde(rename = "memMb")]
    pub mem_mb: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfigFile {
    #[serde(rename = "serverUrl")]
    pub server_url: String,
    pub token: String,
    #[serde(rename = "roomId")]
    pub room_id: String,
    #[serde(rename = "roomName")]
    pub room_name: String,
    #[serde(rename = "gridIntervalMs")]
    pub grid_interval_ms: u64,
    #[serde(rename = "focusIntervalMs")]
    pub focus_interval_ms: u64,
}

/// Messages sent from Branch Agent -> Admin Hub Server
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum AgentToServerMsg {
    #[serde(rename = "register")]
    Register {
        #[serde(rename = "machineId")]
        machine_id: String,
        hostname: String,
        ip: String,
        mac: String,
        #[serde(rename = "osUser")]
        os_user: String,
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "screenW")]
        screen_w: u32,
        #[serde(rename = "screenH")]
        screen_h: u32,
        locked: bool,
        #[serde(default)]
        frozen: bool,
        cpu: u32,
        #[serde(rename = "ramPct")]
        ram_pct: u32,
        #[serde(rename = "activeWindow")]
        active_window: String,
    },
    #[serde(rename = "telemetry")]
    Telemetry {
        cpu: u32,
        #[serde(rename = "ramPct")]
        ram_pct: u32,
        #[serde(rename = "activeWindow")]
        active_window: String,
        locked: bool,
        #[serde(default)]
        frozen: bool,
        #[serde(default)]
        input_focused: bool,
        #[serde(rename = "screenW")]
        screen_w: u32,
        #[serde(rename = "screenH")]
        screen_h: u32,
    },
    #[serde(rename = "frame")]
    Frame {
        mode: String,
        w: u32,
        h: u32,
        #[serde(default)]
        cur_x: i32,
        #[serde(default)]
        cur_y: i32,
        #[serde(default)]
        img_w: u32,
        #[serde(default)]
        img_h: u32,
        data: String,
    },
    #[serde(rename = "processes")]
    Processes { processes: Vec<ProcessInfo> },
    #[serde(rename = "transfer_status")]
    TransferStatus {
        transfer_id: String,
        file_name: String,
        ok: bool,
        message: String,
        #[serde(default)]
        saved_path: String,
    },
}

/// Messages sent from Admin Hub Server -> Branch Agent
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ServerToAgentMsg {
    #[serde(rename = "set_stream_mode")]
    SetStreamMode { mode: String },
    #[serde(rename = "mouse")]
    Mouse {
        action: String,
        x: f64,
        y: f64,
        #[serde(default)]
        button: i32,
        #[serde(default)]
        delta: i32,
    },
    #[serde(rename = "mouse_rel")]
    MouseRel { dx: f64, dy: f64 },
    #[serde(rename = "key")]
    Key {
        action: String,
        #[serde(rename = "keyCode")]
        key_code: u16,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
    },
    #[serde(rename = "key_replace")]
    KeyReplace {
        #[serde(default)]
        backspaces: u32,
        #[serde(default)]
        text: String,
    },
    #[serde(rename = "hotkey")]
    Hotkey { keys: Vec<String> },
    /// One chunk of a file pushed from the teacher PC to a student PC.
    #[serde(rename = "file_chunk")]
    FileChunk {
        transfer_id: String,
        file_name: String,
        #[serde(default)]
        dest_dir: String,
        offset: u64,
        total_size: u64,
        data: String,
        is_last: bool,
        #[serde(default)]
        run_after: bool,
        #[serde(default)]
        run_args: String,
    },
    #[serde(rename = "command")]
    Command {
        action: String,
        #[serde(default)]
        message: String,
        #[serde(default)]
        pid: u32,
        #[serde(default)]
        url: String,
        #[serde(default)]
        shortcut: String,
    },
}

/// Detect the active outbound LAN IPv4 address using UDP socket routing table lookup
pub fn detect_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.starts_with("127.") && !ip.starts_with("0.") {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Keep only the final file name component and strip characters Windows does not allow.
pub fn sanitize_file_name(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or("file.bin");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if "<>:\"|?*".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "file.bin".to_string()
    } else {
        trimmed
    }
}

/// Expand %USERPROFILE%, %PUBLIC%, %TEMP%... in a destination folder. Empty = teacher documents folder on Desktop.
pub fn resolve_dest_dir(dest: &str) -> PathBuf {
    let mut s = dest.trim().trim_matches('"').to_string();
    if s.is_empty() {
        s = "%USERPROFILE%\\Desktop\\Tai_Lieu_Tu_Giao_Vien".to_string();
    }
    for var in ["USERPROFILE", "PUBLIC", "TEMP", "LOCALAPPDATA", "APPDATA", "USERNAME"] {
        let key = format!("%{}%", var);
        if s.to_ascii_uppercase().contains(&key) {
            if let Ok(val) = std::env::var(var) {
                let upper = s.to_ascii_uppercase();
                if let Some(pos) = upper.find(&key) {
                    s.replace_range(pos..pos + key.len(), &val);
                }
            }
        }
    }
    PathBuf::from(s)
}

/// Detect the primary physical MAC address via `getmac /fo csv /nh` (hidden console)
pub fn detect_primary_mac() -> String {
    if let Ok(out) = Command::new("getmac")
        .args(["/fo", "csv", "/nh"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(first_col) = trimmed.split(',').next() {
                let clean = first_col.trim().trim_matches('"').replace('-', ":").to_uppercase();
                if clean.len() == 17 && clean != "00:00:00:00:00:00" && !clean.contains("N/A") {
                    return clean;
                }
            }
        }
    }
    String::new()
}
