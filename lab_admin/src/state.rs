use base64::Engine;
use chrono::Local;
use lab_shared::win_control::{
    capture_screen_jpeg, execute_power_action, get_active_window_title, get_ram_percent,
    get_screen_size, install_winget, kill_process_by_pid, open_url_or_app, prevent_system_sleep,
    run_installer, send_shortcut, show_alert_box, CpuTracker,
};
use lab_shared::wol::send_wake_on_lan;
use lab_shared::{
    detect_lan_ip, detect_primary_mac, resolve_dest_dir, sanitize_file_name, AgentConfigFile,
    AuditLogEntry, MachineRecord, ProcessInfo, Room, ServerToAgentMsg,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const HOST_PC_ID: &str = "HOST-PC";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminConfig {
    pub admin_username: String,
    pub password_salt: String,
    pub password_hash: String,
    pub agent_token: String,
    #[serde(default = "default_mobile_pin")]
    pub mobile_pin: String,
    #[serde(default = "default_session_secret")]
    pub session_secret: String,
    #[serde(default = "default_auto_tunnel")]
    pub auto_tunnel: bool,
    pub port: u16,
}

fn default_mobile_pin() -> String {
    "SM84-U44Q".to_string()
}

fn default_session_secret() -> String {
    random_hex(32)
}

fn default_auto_tunnel() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedDb {
    pub rooms: Vec<Room>,
    pub machines: HashMap<String, MachineRecord>,
    pub audit_logs: Vec<AuditLogEntry>,
}

#[derive(Debug, Clone)]
pub struct LiveFrame {
    pub revision: u64,
    pub width: usize,
    pub height: usize,
    pub screen_w: u32,
    pub screen_h: u32,
    pub cur_x: i32,
    pub cur_y: i32,
    pub rgba: Vec<u8>,
    pub raw_jpeg: Vec<u8>,
}

#[derive(Debug)]
pub struct LiveAgentState {
    pub tx: Sender<ServerToAgentMsg>,
    pub online: bool,
    pub locked: bool,
    pub frozen: bool,
    pub input_focused: bool,
    pub cpu: u32,
    pub ram_pct: u32,
    pub active_window: String,
    pub screen_w: u32,
    pub screen_h: u32,
    pub os_user: String,
    pub hostname: String,
    pub ip: String,
    pub mac: String,
    pub stream_mode: String,
    pub latest_frame: Option<LiveFrame>,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Debug, Clone)]
pub struct ScannedHost {
    pub ip: String,
    pub name: String,
    pub mac: String,
    pub ports: Vec<u16>,
    pub is_windows_likely: bool,
}

pub struct AppState {
    pub base_dir: PathBuf,
    pub server_ip: String,
    pub host_name: String,
    pub host_user: String,
    pub host_mac: String,
    pub host_cpu: u32,
    pub host_ram: u32,
    pub host_window: String,
    pub host_screen_w: u32,
    pub host_screen_h: u32,
    pub host_thumb_b64: String,
    pub host_thumb_rgba: Option<(usize, usize, Vec<u8>)>,
    pub host_thumb_rev: u64,
    pub config: AdminConfig,
    pub db: PersistedDb,
    pub live_agents: HashMap<String, LiveAgentState>,
    pub frame_counter: u64,
    pub focused_machine: Option<String>,
    pub scan_in_progress: bool,
    pub scan_results: Vec<ScannedHost>,
    pub scan_status: String,
    pub server_running: bool,
    pub server_error: Option<String>,
    pub tunnel_url: Option<String>,
    pub tunnel_status: String,
    pub qr_rgba: Option<(usize, usize, Vec<u8>)>,
    pub qr_revision: u64,
    pub transfer_status_msg: Option<String>,
    pub auth_failures: HashMap<String, Vec<Instant>>,
    pub auth_lockouts: HashMap<String, Instant>,
}

pub type SharedState = Arc<Mutex<AppState>>;

pub fn random_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn hash_password(salt: &str, password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(b":");
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AppState {
    pub fn load_or_init() -> Self {
        prevent_system_sleep();

        let base_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));

        let data_dir = base_dir.join("data");
        let _ = fs::create_dir_all(&data_dir);

        let cfg_path = data_dir.join("config.json");
        let config = if cfg_path.exists() {
            fs::read_to_string(&cfg_path)
                .ok()
                .and_then(|s| serde_json::from_str::<AdminConfig>(&s).ok())
                .unwrap_or_else(Self::default_config)
        } else {
            let c = Self::default_config();
            let _ = fs::write(&cfg_path, serde_json::to_string_pretty(&c).unwrap_or_default());
            c
        };

        let db_path = data_dir.join("db.json");
        let db = if db_path.exists() {
            fs::read_to_string(&db_path)
                .ok()
                .and_then(|s| serde_json::from_str::<PersistedDb>(&s).ok())
                .unwrap_or_else(Self::default_db)
        } else {
            let d = Self::default_db();
            let _ = fs::write(&db_path, serde_json::to_string_pretty(&d).unwrap_or_default());
            d
        };

        let (sw, sh) = get_screen_size();
        let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PCTuanBeo".to_string());
        let host_user = std::env::var("USERNAME").unwrap_or_else(|_| "User".to_string());

        Self {
            base_dir,
            server_ip: detect_lan_ip(),
            host_name,
            host_user,
            host_mac: detect_primary_mac(),
            host_cpu: 0,
            host_ram: get_ram_percent(),
            host_window: get_active_window_title(),
            host_screen_w: sw,
            host_screen_h: sh,
            host_thumb_b64: String::new(),
            host_thumb_rgba: None,
            host_thumb_rev: 0,
            config,
            db,
            live_agents: HashMap::new(),
            frame_counter: 0,
            focused_machine: None,
            scan_in_progress: false,
            scan_results: Vec::new(),
            scan_status: String::new(),
            server_running: false,
            server_error: None,
            tunnel_url: None,
            tunnel_status: "Chưa bật đường truyền 4G/5G".to_string(),
            qr_rgba: None,
            qr_revision: 0,
            transfer_status_msg: None,
            auth_failures: HashMap::new(),
            auth_lockouts: HashMap::new(),
        }
    }

    fn default_config() -> AdminConfig {
        let salt = random_hex(16);
        let password_hash = hash_password(&salt, "admin@2026");
        AdminConfig {
            admin_username: "admin".to_string(),
            password_salt: salt,
            password_hash,
            agent_token: random_hex(20),
            mobile_pin: "SM84-U44Q".to_string(),
            session_secret: random_hex(32),
            auto_tunnel: true,
            port: 8080,
        }
    }

    fn default_db() -> PersistedDb {
        let rooms = vec![
            Room {
                id: "room-01".to_string(),
                name: "Phòng Máy 01 (LAN 10.0.0)".to_string(),
                subnet: "10.0.0.0/24".to_string(),
                description: "Phòng máy chính 40 chỗ ngồi".to_string(),
                seats: 40,
            },
            Room {
                id: "room-02".to_string(),
                name: "Phòng Máy 02".to_string(),
                subnet: "10.0.0.0/24".to_string(),
                description: "Phòng thực hành số 2 (40 máy)".to_string(),
                seats: 40,
            },
            Room {
                id: "room-03".to_string(),
                name: "Phòng Máy 03".to_string(),
                subnet: "192.168.10.0/24".to_string(),
                description: "Phòng máy VLAN phụ (40 máy)".to_string(),
                seats: 40,
            },
        ];

        let mut machines = HashMap::new();
        let initial_pcs = [
            ("10.0.0.36", "demo1111", "E4:54:E8:BF:09:60", "Máy trạm phòng 01", 1),
            ("10.0.0.72", "Admin-PC", "14:13:33:72:84:5D", "Máy trạm phòng 01", 2),
            ("10.0.0.81", "LAPTOPASUS", "AE:D5:A0:77:BC:91", "Laptop kết nối LAN", 3),
            ("10.0.0.101", "DESKTOP-BGCQH6T", "00:91:9E:F2:12:64", "Máy trạm phòng 01", 4),
            ("10.0.0.106", "DESKTOP-MSQO0PP", "40:74:E0:40:D9:EA", "Máy trạm phòng 01", 5),
            ("10.0.0.168", "HOANGNUYEN", "CC:2F:71:B6:12:28", "Máy trạm phòng 01", 6),
            ("10.0.0.175", "DESKTOP-3NMA3DJ", "E8:CF:83:36:A5:76", "Máy trạm phòng 01", 7),
        ];
        for (ip, name, mac, note, seat) in initial_pcs {
            machines.insert(
                ip.to_string(),
                MachineRecord {
                    id: ip.to_string(),
                    name: name.to_string(),
                    ip: ip.to_string(),
                    mac: mac.to_string(),
                    room_id: "room-01".to_string(),
                    os_user: String::new(),
                    note: note.to_string(),
                    last_seen: None,
                    seat,
                },
            );
        }

        PersistedDb {
            rooms,
            machines,
            audit_logs: Vec::new(),
        }
    }

    pub fn save_config(&self) {
        let p = self.base_dir.join("data").join("config.json");
        if let Ok(text) = serde_json::to_string_pretty(&self.config) {
            let _ = fs::write(p, text);
        }
    }

    pub fn save_db(&self) {
        let p = self.base_dir.join("data").join("db.json");
        if let Ok(text) = serde_json::to_string_pretty(&self.db) {
            let _ = fs::write(p, text);
        }
    }

    pub fn verify_login(&self, user: &str, pass: &str) -> bool {
        user == self.config.admin_username
            && hash_password(&self.config.password_salt, pass) == self.config.password_hash
    }

    pub fn verify_mobile_access(&mut self, submitted: &str, client_ip: &str) -> Result<String, String> {
        let now = Instant::now();
        if let Some(&until) = self.auth_lockouts.get(client_ip) {
            if until > now {
                let rem = (until - now).as_secs() + 1;
                return Err(format!("Nhập sai quá nhiều lần. Thử lại sau {} giây.", rem));
            }
            self.auth_lockouts.remove(client_ip);
        }

        let clean_sub = submitted
            .trim()
            .replace([' ', '-'], "")
            .to_ascii_uppercase();
        let clean_pin = self
            .config
            .mobile_pin
            .trim()
            .replace([' ', '-'], "")
            .to_ascii_uppercase();
        let admin_ok =
            hash_password(&self.config.password_salt, submitted.trim()) == self.config.password_hash;

        if (!clean_sub.is_empty() && clean_sub == clean_pin) || admin_ok {
            self.auth_failures.remove(client_ip);
            self.add_audit("ĐIỆN THOẠI", client_ip, "Đăng nhập ứng dụng S25 Ultra thành công");
            return Ok(self.issue_session_token());
        }

        let fail_count = {
            let entry = self.auth_failures.entry(client_ip.to_string()).or_default();
            entry.retain(|t| now.duration_since(*t) < Duration::from_secs(300));
            entry.push(now);
            entry.len()
        };
        self.add_audit("CẢNH BÁO PIN", client_ip, &format!("Sai mã lần {}", fail_count));

        if fail_count >= 5 {
            self.auth_lockouts
                .insert(client_ip.to_string(), now + Duration::from_secs(300));
            return Err("Sai mã quá 5 lần. Tạm khóa 5 phút.".to_string());
        }

        let left = 5 - fail_count;
        Err(format!("Mã PIN không đúng (còn {} lần thử).", left))
    }

    pub fn issue_session_token(&self) -> String {
        let exp = unix_now_secs() + 30 * 24 * 3600;
        let nonce = random_hex(12);
        let payload = format!("{}.{}", exp, nonce);
        let sig = hash_password(&self.config.session_secret, &payload);
        format!("{}.{}", payload, sig)
    }

    pub fn verify_session_token(&self, token: &str) -> bool {
        let parts: Vec<&str> = token.trim().split('.').collect();
        if parts.len() != 3 {
            return false;
        }
        let Ok(exp) = parts[0].parse::<u64>() else {
            return false;
        };
        if exp < unix_now_secs() {
            return false;
        }
        let payload = format!("{}.{}", parts[0], parts[1]);
        let expected = hash_password(&self.config.session_secret, &payload);
        parts[2] == expected
    }

    pub fn change_password(&mut self, current: &str, new_pass: &str) -> Result<(), String> {
        if hash_password(&self.config.password_salt, current) != self.config.password_hash {
            return Err("Mật khẩu hiện tại không đúng!".to_string());
        }
        if new_pass.len() < 6 {
            return Err("Mật khẩu mới phải có ít nhất 6 ký tự!".to_string());
        }
        let salt = random_hex(16);
        self.config.password_hash = hash_password(&salt, new_pass);
        self.config.password_salt = salt;
        self.save_config();
        self.add_audit("BẢO MẬT", "Tài khoản Admin", "Đã đổi mật khẩu quản trị");
        Ok(())
    }

    pub fn change_mobile_pin(&mut self, current: &str, new_pin: &str) -> Result<String, String> {
        let clean_cur = current.trim().replace([' ', '-'], "").to_ascii_uppercase();
        let clean_exp = self
            .config
            .mobile_pin
            .trim()
            .replace([' ', '-'], "")
            .to_ascii_uppercase();
        let admin_ok =
            hash_password(&self.config.password_salt, current.trim()) == self.config.password_hash;

        if clean_cur != clean_exp && !admin_ok {
            return Err("Mã PIN hiện tại không đúng!".to_string());
        }
        if new_pin.trim().replace([' ', '-'], "").len() < 6 {
            return Err("Mã PIN mới phải có ít nhất 6 ký tự!".to_string());
        }
        self.config.mobile_pin = new_pin.trim().to_string();
        self.config.session_secret = random_hex(32);
        self.save_config();
        self.add_audit("BẢO MẬT", "Mã PIN Android", "Đã đổi mã truy cập điện thoại mới");
        Ok(self.issue_session_token())
    }

    pub fn rotate_token(&mut self) {
        self.config.agent_token = random_hex(20);
        self.save_config();
        self.add_audit("BẢO MẬT", "Agent Token", "Đã xoay vòng mã kết nối máy nhánh mới");
    }

    pub fn add_audit(&mut self, action: &str, target: &str, detail: &str) {
        self.db.audit_logs.insert(
            0,
            AuditLogEntry {
                time: Local::now().format("%H:%M:%S %d/%m/%Y").to_string(),
                action: action.to_string(),
                target: target.to_string(),
                detail: detail.to_string(),
            },
        );
        if self.db.audit_logs.len() > 200 {
            self.db.audit_logs.truncate(200);
        }
        self.save_db();
    }

    pub fn send_to_agent(&self, machine_id: &str, msg: ServerToAgentMsg) -> bool {
        if let Some(agent) = self.live_agents.get(machine_id) {
            if agent.online {
                return agent.tx.send(msg).is_ok();
            }
        }
        false
    }

    pub fn dispatch_command_to_target(
        &mut self,
        machine_id: &str,
        action: &str,
        message: &str,
        pid: u32,
        url: &str,
        shortcut: &str,
    ) -> Result<String, String> {
        if action == "wol" {
            let mac = if machine_id == HOST_PC_ID {
                self.host_mac.clone()
            } else {
                self.db
                    .machines
                    .get(machine_id)
                    .map(|m| m.mac.clone())
                    .unwrap_or_default()
            };
            if mac.trim().is_empty() {
                return Err("Máy này chưa có địa chỉ MAC để gửi Wake-on-LAN.".to_string());
            }
            let res = send_wake_on_lan(&mac, "255.255.255.255")?;
            self.add_audit("WAKE-ON-LAN", machine_id, &res);
            return Ok(res);
        }

        if machine_id == HOST_PC_ID {
            let msg = match action {
                "alert" => {
                    show_alert_box(message.to_string());
                    "Đã hiển thị thông báo trên máy chủ.".to_string()
                }
                "kill_process" => {
                    kill_process_by_pid(pid);
                    format!("Đã đóng tiến trình PID {}.", pid)
                }
                "open_url" => {
                    open_url_or_app(url);
                    format!("Đã mở {} trên máy chủ.", url)
                }
                "shortcut" => {
                    send_shortcut(shortcut);
                    format!("Đã gửi phím tắt {}.", shortcut)
                }
                "shutdown" | "restart" | "sleep" | "lock_windows" | "monitor_off"
                | "monitor_on" | "cancel_shutdown" => execute_power_action(action)?,
                "install_winget" => install_winget(url)?,
                _ => return Err(format!("Lệnh '{}' không áp dụng cho máy chủ.", action)),
            };
            self.add_audit("ĐIỀU KHIỂN HUB", &self.host_name.clone(), &format!("Lệnh: {}", action));
            return Ok(msg);
        }

        let sent = self.send_to_agent(
            machine_id,
            ServerToAgentMsg::Command {
                action: action.to_string(),
                message: message.to_string(),
                pid,
                url: url.to_string(),
                shortcut: shortcut.to_string(),
            },
        );
        if !sent {
            return Err("Máy nhánh hiện đang ngoại tuyến.".to_string());
        }
        if action == "lock" || action == "unlock" {
            if let Some(a) = self.live_agents.get_mut(machine_id) {
                a.locked = action == "lock";
            }
        } else if action == "freeze" || action == "unfreeze" {
            if let Some(a) = self.live_agents.get_mut(machine_id) {
                a.frozen = action == "freeze";
            }
        }
        let name = self
            .db
            .machines
            .get(machine_id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| machine_id.to_string());
        self.add_audit("CAN THIỆP", &name, &format!("Lệnh: {}", action));
        Ok(format!("Đã gửi lệnh '{}' tới {}.", action, name))
    }

    pub fn dispatch_room_command(
        &mut self,
        room_id: &str,
        action: &str,
        message: &str,
        url: &str,
    ) -> Result<String, String> {
        let targets: Vec<(String, String)> = self
            .db
            .machines
            .values()
            .filter(|m| room_id == "all" || m.room_id == room_id)
            .map(|m| (m.id.clone(), m.mac.clone()))
            .collect();

        if action == "wol" {
            let mut count = 0usize;
            for (_id, mac) in targets {
                if !mac.trim().is_empty() && send_wake_on_lan(&mac, "255.255.255.255").is_ok() {
                    count += 1;
                }
            }
            self.add_audit("BẬT CẢ PHÒNG (WoL)", room_id, &format!("Đã phát WoL tới {} máy", count));
            return Ok(format!("Đã phát tín hiệu bật nguồn tới {} máy có lưu MAC.", count));
        }

        let mut count = 0usize;
        for (id, _) in targets {
            if self.send_to_agent(
                &id,
                ServerToAgentMsg::Command {
                    action: action.to_string(),
                    message: message.to_string(),
                    pid: 0,
                    url: url.to_string(),
                    shortcut: String::new(),
                },
            ) {
                count += 1;
                if action == "lock" || action == "unlock" {
                    if let Some(a) = self.live_agents.get_mut(&id) {
                        a.locked = action == "lock";
                    }
                } else if action == "freeze" || action == "unfreeze" {
                    if let Some(a) = self.live_agents.get_mut(&id) {
                        a.frozen = action == "freeze";
                    }
                }
            }
        }
        self.add_audit("LỆNH CẢ PHÒNG", room_id, &format!("{} -> {} máy", action, count));
        Ok(format!("Đã thực thi '{}' trên {} máy đang trực tuyến.", action, count))
    }

    pub fn next_free_seat(&self, room_id: &str) -> u32 {
        let max_seats = self
            .db
            .rooms
            .iter()
            .find(|r| r.id == room_id)
            .map(|r| r.seats.max(40))
            .unwrap_or(40);
        let used: std::collections::HashSet<u32> = self
            .db
            .machines
            .values()
            .filter(|m| m.room_id == room_id && m.seat > 0)
            .map(|m| m.seat)
            .collect();
        for s in 1..=max_seats {
            if !used.contains(&s) {
                return s;
            }
        }
        0
    }

    pub fn add_or_update_machine(
        &mut self,
        room_id: &str,
        name: &str,
        ip: &str,
        mac: &str,
        seat: u32,
        note: &str,
    ) -> Result<MachineRecord, String> {
        let clean_ip = ip.trim();
        let clean_name = name.trim();
        if clean_ip.is_empty() && clean_name.is_empty() {
            return Err("Vui lòng nhập ít nhất Tên máy hoặc địa chỉ IP.".to_string());
        }
        let target_room = if self.db.rooms.iter().any(|r| r.id == room_id) {
            room_id.to_string()
        } else {
            self.db
                .rooms
                .first()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| "room-01".to_string())
        };
        let id = if !clean_ip.is_empty() {
            clean_ip.to_string()
        } else {
            format!("pc-{}", random_hex(4))
        };
        let final_seat = if seat > 0 {
            seat
        } else {
            self.next_free_seat(&target_room)
        };
        let rec = MachineRecord {
            id: id.clone(),
            name: if clean_name.is_empty() {
                id.clone()
            } else {
                clean_name.to_string()
            },
            ip: clean_ip.to_string(),
            mac: mac.trim().replace('-', ":").to_uppercase(),
            room_id: target_room.clone(),
            os_user: String::new(),
            note: note.trim().to_string(),
            last_seen: None,
            seat: final_seat,
        };
        self.db.machines.insert(id, rec.clone());
        self.save_db();
        self.add_audit(
            "THÊM MÁY MỚI",
            &rec.name,
            &format!("Phòng: {} | Vị trí: Máy {} | IP: {}", target_room, final_seat, rec.ip),
        );
        Ok(rec)
    }

    pub fn push_file_to_targets(
        &mut self,
        targets: Vec<String>,
        file_name: &str,
        bytes: Vec<u8>,
        dest_dir: &str,
        run_after: bool,
        run_args: &str,
    ) -> Result<String, String> {
        if targets.is_empty() {
            return Err("Chưa chọn máy đích nào.".to_string());
        }
        let safe_name = sanitize_file_name(file_name);
        let total_size = bytes.len() as u64;
        let tid = format!("tr_{}", random_hex(6));

        let mut online_agents: Vec<(String, Sender<ServerToAgentMsg>)> = Vec::new();
        let mut include_host = false;
        for id in &targets {
            if id == HOST_PC_ID {
                include_host = true;
            } else if let Some(a) = self.live_agents.get(id) {
                if a.online {
                    online_agents.push((id.clone(), a.tx.clone()));
                }
            }
        }

        if include_host {
            let dir = resolve_dest_dir(dest_dir);
            fs::create_dir_all(&dir).map_err(|e| format!("Lỗi tạo thư mục: {}", e))?;
            let path = dir.join(&safe_name);
            fs::write(&path, &bytes).map_err(|e| format!("Lỗi ghi tệp: {}", e))?;
            if run_after {
                let _ = run_installer(&path, run_args);
            }
        }

        let agent_count = online_agents.len();
        if agent_count > 0 {
            let fname_clone = safe_name.clone();
            let dest_clone = dest_dir.to_string();
            let args_clone = run_args.to_string();
            let tid_clone = tid.clone();
            thread::spawn(move || {
                const CHUNK_SIZE: usize = 192 * 1024;
                if bytes.is_empty() {
                    for (_id, tx) in &online_agents {
                        let _ = tx.send(ServerToAgentMsg::FileChunk {
                            transfer_id: tid_clone.clone(),
                            file_name: fname_clone.clone(),
                            dest_dir: dest_clone.clone(),
                            offset: 0,
                            total_size: 0,
                            data: String::new(),
                            is_last: true,
                            run_after,
                            run_args: args_clone.clone(),
                        });
                    }
                    return;
                }
                let mut offset: u64 = 0;
                let chunks: Vec<&[u8]> = bytes.chunks(CHUNK_SIZE).collect();
                let last_idx = chunks.len().saturating_sub(1);
                for (idx, chunk) in chunks.into_iter().enumerate() {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(chunk);
                    let is_last = idx == last_idx;
                    for (_id, tx) in &online_agents {
                        let _ = tx.send(ServerToAgentMsg::FileChunk {
                            transfer_id: tid_clone.clone(),
                            file_name: fname_clone.clone(),
                            dest_dir: dest_clone.clone(),
                            offset,
                            total_size,
                            data: b64.clone(),
                            is_last,
                            run_after,
                            run_args: args_clone.clone(),
                        });
                    }
                    offset += chunk.len() as u64;
                }
            });
        }

        let sent_total = agent_count + usize::from(include_host);
        if sent_total == 0 {
            return Err("Không có máy nào đang trực tuyến để nhận tệp.".to_string());
        }
        let action_lbl = if run_after { "CÀI PHẦN MỀM" } else { "CHUYỂN DỮ LIỆU" };
        self.add_audit(
            action_lbl,
            &safe_name,
            &format!("Gửi tới {} máy ({} KB)", sent_total, (total_size / 1024).max(1)),
        );
        Ok(format!(
            "Đang {} '{}' tới {} máy đang trực tuyến!",
            if run_after { "gửi & cài đặt" } else { "chuyển dữ liệu" },
            safe_name,
            sent_total
        ))
    }

    pub fn set_focused_machine(&mut self, target: Option<String>) {
        self.focused_machine = target.clone();
        for (id, agent) in self.live_agents.iter_mut() {
            if !agent.online {
                continue;
            }
            let desired = match &target {
                Some(t) if t == id => "focus",
                _ => "grid",
            };
            if agent.stream_mode != desired {
                agent.stream_mode = desired.to_string();
                let _ = agent.tx.send(ServerToAgentMsg::SetStreamMode {
                    mode: desired.to_string(),
                });
            }
        }
    }

    pub fn find_agent_exe(&self) -> Option<PathBuf> {
        let candidates = [
            self.base_dir.join("LabAgent.exe"),
            self.base_dir.join("client_package").join("LabAgent.exe"),
            PathBuf::from(r"C:\Users\Hactech\.gemini\antigravity\scratch\rust-lab-remote\dist\LabAgent.exe"),
        ];
        for c in &candidates {
            if c.exists() {
                return Some(c.clone());
            }
        }
        None
    }

    pub fn build_client_package(&mut self, room_id: &str) -> Result<PathBuf, String> {
        let pkg_dir = self.base_dir.join("client_package");
        fs::create_dir_all(&pkg_dir).map_err(|e| e.to_string())?;

        let room = self
            .db
            .rooms
            .iter()
            .find(|r| r.id == room_id)
            .cloned()
            .unwrap_or_else(|| self.db.rooms[0].clone());

        let agent_cfg = AgentConfigFile {
            server_url: format!("ws://{}:{}/ws/agent", self.server_ip, self.config.port),
            token: self.config.agent_token.clone(),
            room_id: room.id.clone(),
            room_name: room.name.clone(),
            grid_interval_ms: 2000,
            focus_interval_ms: 120,
        };

        let cfg_text = serde_json::to_string_pretty(&agent_cfg).map_err(|e| e.to_string())?;
        fs::write(pkg_dir.join("agent_config.json"), cfg_text).map_err(|e| e.to_string())?;

        if let Some(exe_src) = self.find_agent_exe() {
            let dst = pkg_dir.join("LabAgent.exe");
            if exe_src != dst {
                let _ = fs::copy(&exe_src, &dst);
            }
        }

        let run_bat = format!(
            "@echo off\r\ntitle LabAgent Rust - Ket noi Phong May\r\nstart \"\" \"%~dp0LabAgent.exe\"\r\necho [OK] LabAgent da khoi chay ngam.\r\necho May chu Hub: ws://{}:{}/ws/agent\r\ntimeout /t 3 >nul\r\n",
            self.server_ip, self.config.port
        );
        let _ = fs::write(pkg_dir.join("CHAY_AGENT_MAY_NHANH.bat"), run_bat);

        let install_bat = format!(
            "@echo off\r\ntitle Cai dat LabAgent tu dong khoi dong cung Windows\r\nset \"TARGET=%LOCALAPPDATA%\\LabAgentRust\"\r\nif not exist \"%TARGET%\" mkdir \"%TARGET%\"\r\ntaskkill /F /IM LabAgent.exe >nul 2>&1\r\ncopy /Y \"%~dp0LabAgent.exe\" \"%TARGET%\\LabAgent.exe\" >nul\r\ncopy /Y \"%~dp0agent_config.json\" \"%TARGET%\\agent_config.json\" >nul\r\nreg add \"HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\" /v \"RustLabAgent\" /t REG_SZ /d \"\\\"%TARGET%\\LabAgent.exe\\\"\" /f >nul\r\nstart \"\" \"%TARGET%\\LabAgent.exe\"\r\necho [OK] Da cai dat thanh cong -> {}:{}\r\ntimeout /t 4 >nul\r\n",
            self.server_ip, self.config.port
        );
        let _ = fs::write(pkg_dir.join("CAI_TU_DONG_KHOI_DONG.bat"), install_bat);

        self.add_audit(
            "ĐÓNG GÓI",
            &room.name,
            &format!("Đã xuất bộ cài vào {}", pkg_dir.display()),
        );
        Ok(pkg_dir)
    }

    pub fn lan_one_liner(&self, room_id: &str) -> String {
        format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm 'http://{}:{}/agent-download/install.ps1?room={}&k={}' | iex\"",
            self.server_ip, self.config.port, room_id, self.config.agent_token
        )
    }

    pub fn save_snapshot(&self, machine_id: &str) -> Result<PathBuf, String> {
        let dir = self.base_dir.join("screenshots");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let safe_id = machine_id.replace(['.', ':', '/', '\\'], "_");
        let fname = format!("snap_{}_{}.jpg", safe_id, Local::now().format("%Y%m%d_%H%M%S"));
        let out_path = dir.join(fname);

        if machine_id == HOST_PC_ID {
            let frame = capture_screen_jpeg(1920, 82)
                .ok_or_else(|| "Không chụp được màn hình máy chủ".to_string())?;
            fs::write(&out_path, &frame.jpeg_bytes).map_err(|e| e.to_string())?;
            return Ok(out_path);
        }

        let agent = self
            .live_agents
            .get(machine_id)
            .ok_or_else(|| "Máy chưa kết nối".to_string())?;
        let frame = agent
            .latest_frame
            .as_ref()
            .ok_or_else(|| "Chưa có ảnh chụp màn hình".to_string())?;
        fs::write(&out_path, &frame.raw_jpeg).map_err(|e| e.to_string())?;
        Ok(out_path)
    }
}

pub fn start_host_telemetry_thread(state: SharedState) {
    thread::spawn(move || {
        let mut cpu = CpuTracker::new();
        loop {
            let cpu_pct = cpu.sample();
            let ram_pct = get_ram_percent();
            let win_title = get_active_window_title();
            let (sw, sh) = get_screen_size();
            let (thumb_b64, thumb_rgba) = capture_screen_jpeg(384, 48)
                .map(|f| {
                    let b64 = format!(
                        "data:image/jpeg;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&f.jpeg_bytes)
                    );
                    let rgba = decode_jpeg_to_rgba(&f.jpeg_bytes);
                    (b64, rgba)
                })
                .unwrap_or_default();

            if let Ok(mut st) = state.lock() {
                st.host_cpu = cpu_pct;
                st.host_ram = ram_pct;
                st.host_window = win_title;
                st.host_screen_w = sw;
                st.host_screen_h = sh;
                if !thumb_b64.is_empty() {
                    st.host_thumb_b64 = thumb_b64;
                }
                if thumb_rgba.is_some() {
                    st.host_thumb_rgba = thumb_rgba;
                    st.host_thumb_rev += 1;
                }
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

pub fn decode_jpeg_to_rgba(raw_jpeg: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let img = image::load_from_memory_with_format(raw_jpeg, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((w as usize, h as usize, rgba.into_raw()))
}

#[allow(dead_code)]
pub fn ensure_dir(p: &Path) {
    let _ = fs::create_dir_all(p);
}
