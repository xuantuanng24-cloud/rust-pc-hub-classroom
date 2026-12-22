#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use base64::Engine;
use lab_shared::win_control::{
    capture_screen_jpeg, enable_dpi_awareness, execute_power_action, freeze_input,
    get_active_window_title, get_ram_percent, get_screen_size, handle_key_vk, handle_mouse_abs,
    handle_mouse_button_here, handle_mouse_rel, handle_mouse_scroll, hide_lock_overlay,
    install_winget, is_frozen, is_locked, is_text_input_focused, kill_process_by_pid,
    list_visible_processes, open_url_or_app, run_installer, send_hotkey, send_replace_text,
    send_shortcut, show_alert_box, show_lock_overlay, unfreeze_input, CpuTracker,
};
use lab_shared::{
    detect_lan_ip, detect_primary_mac, resolve_dest_dir, sanitize_file_name, AgentConfigFile,
    AgentToServerMsg, ServerToAgentMsg,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::Message;

fn load_config() -> AgentConfigFile {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let cfg_path = exe_dir.join("agent_config.json");
    if let Ok(text) = fs::read_to_string(&cfg_path) {
        if let Ok(cfg) = serde_json::from_str::<AgentConfigFile>(&text) {
            return cfg;
        }
    }
    AgentConfigFile {
        server_url: "ws://127.0.0.1:8080/ws/agent".to_string(),
        token: String::new(),
        room_id: "room-01".to_string(),
        room_name: "Phòng Máy 01".to_string(),
        grid_interval_ms: 2000,
        focus_interval_ms: 120,
    }
}

fn set_ws_read_timeout(ws: &mut tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>) {
    match ws.get_mut() {
        tungstenite::stream::MaybeTlsStream::Plain(tcp) => {
            let _ = tcp.set_read_timeout(Some(Duration::from_millis(35)));
        }
        tungstenite::stream::MaybeTlsStream::NativeTls(tls) => {
            let _ = tls.get_mut().set_read_timeout(Some(Duration::from_millis(35)));
        }
        _ => {}
    }
}

struct IncomingFile {
    file: File,
    path: PathBuf,
    written: u64,
}

/// Write one pushed chunk to disk. Returns a status message when the transfer finishes or fails.
#[allow(clippy::too_many_arguments)]
fn handle_file_chunk(
    incoming: &mut HashMap<String, IncomingFile>,
    tid: &str,
    file_name: &str,
    dest_dir: &str,
    offset: u64,
    data_b64: &str,
    is_last: bool,
    run_after: bool,
    run_args: &str,
) -> Option<AgentToServerMsg> {
    let fail = |msg: String| {
        Some(AgentToServerMsg::TransferStatus {
            transfer_id: tid.to_string(),
            file_name: file_name.to_string(),
            ok: false,
            message: msg,
            saved_path: String::new(),
        })
    };

    let bytes = match base64::engine::general_purpose::STANDARD.decode(data_b64) {
        Ok(b) => b,
        Err(_) => {
            incoming.remove(tid);
            return fail("Dữ liệu tệp bị lỗi khi truyền.".to_string());
        }
    };

    if !incoming.contains_key(tid) {
        if offset != 0 {
            return fail("Thiếu phần đầu của tệp.".to_string());
        }
        let dir = resolve_dest_dir(dest_dir);
        if let Err(e) = fs::create_dir_all(&dir) {
            return fail(format!("Không tạo được thư mục {}: {}", dir.display(), e));
        }
        let path = dir.join(sanitize_file_name(file_name));
        match File::create(&path) {
            Ok(f) => {
                incoming.insert(
                    tid.to_string(),
                    IncomingFile {
                        file: f,
                        path,
                        written: 0,
                    },
                );
            }
            Err(e) => return fail(format!("Không ghi được tệp {}: {}", path.display(), e)),
        }
    }

    let write_err = {
        let entry = incoming.get_mut(tid)?;
        match entry.file.write_all(&bytes) {
            Ok(()) => {
                entry.written += bytes.len() as u64;
                None
            }
            Err(e) => Some(e.to_string()),
        }
    };
    if let Some(e) = write_err {
        incoming.remove(tid);
        return fail(format!("Lỗi ghi tệp: {}", e));
    }

    if !is_last {
        return None;
    }

    let IncomingFile {
        file,
        path,
        written,
    } = incoming.remove(tid)?;
    let _ = file.sync_all();
    drop(file);

    let mut ok = true;
    let mut message = format!("Đã nhận {} byte", written);
    if run_after {
        match run_installer(&path, run_args) {
            Ok(m) => message = format!("{} • {}", message, m),
            Err(e) => {
                ok = false;
                message = e;
            }
        }
    }

    Some(AgentToServerMsg::TransferStatus {
        transfer_id: tid.to_string(),
        file_name: file_name.to_string(),
        ok,
        message,
        saved_path: path.to_string_lossy().to_string(),
    })
}

fn main() {
    enable_dpi_awareness();
    let cfg = load_config();
    let hostname = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "WIN-PC".to_string());
    let os_user = std::env::var("USERNAME").unwrap_or_else(|_| "User".to_string());
    let mut cpu_tracker = CpuTracker::new();

    loop {
        let local_ip = detect_lan_ip();
        let local_mac = detect_primary_mac();
        let sep = if cfg.server_url.contains('?') { "&" } else { "?" };
        let url = format!("{}{}token={}", cfg.server_url, sep, cfg.token);

        if let Ok((mut ws, _)) = tungstenite::connect(&url) {
            set_ws_read_timeout(&mut ws);

            let (sw, sh) = get_screen_size();
            let reg = AgentToServerMsg::Register {
                machine_id: local_ip.clone(),
                hostname: hostname.clone(),
                ip: local_ip.clone(),
                mac: local_mac,
                os_user: os_user.clone(),
                room_id: cfg.room_id.clone(),
                screen_w: sw,
                screen_h: sh,
                locked: is_locked(),
                frozen: is_frozen(),
                cpu: cpu_tracker.sample(),
                ram_pct: get_ram_percent(),
                active_window: get_active_window_title(),
            };
            if let Ok(txt) = serde_json::to_string(&reg) {
                let _ = ws.send(Message::Text(txt));
            }

            let stream_mode = Arc::new(Mutex::new("grid".to_string()));
            let mut incoming: HashMap<String, IncomingFile> = HashMap::new();
            let mut last_frame_at = Instant::now() - Duration::from_secs(10);
            let mut last_telem_at = Instant::now();

            loop {
                match ws.read() {
                    Ok(Message::Text(raw)) => {
                        if let Ok(cmd) = serde_json::from_str::<ServerToAgentMsg>(&raw) {
                            match cmd {
                                ServerToAgentMsg::SetStreamMode { mode } => {
                                    if let Ok(mut g) = stream_mode.lock() {
                                        *g = mode;
                                    }
                                }
                                ServerToAgentMsg::Mouse {
                                    action,
                                    x,
                                    y,
                                    button,
                                    delta,
                                } => {
                                    if let Some(here_act) = action.strip_prefix("here_") {
                                        let btn_name = match button {
                                            2 => "right",
                                            1 => "middle",
                                            _ => "left",
                                        };
                                        handle_mouse_button_here(btn_name, here_act);
                                    } else if action == "wheel_here" {
                                        handle_mouse_scroll(delta, 0);
                                    } else {
                                        handle_mouse_abs(&action, x, y, button, delta);
                                    }
                                }
                                ServerToAgentMsg::MouseRel { dx, dy } => {
                                    handle_mouse_rel(dx, dy);
                                }
                                ServerToAgentMsg::Key {
                                    key_code,
                                    ctrl,
                                    alt,
                                    shift,
                                    ..
                                } => {
                                    handle_key_vk(key_code, ctrl, alt, shift);
                                }
                                ServerToAgentMsg::KeyReplace { backspaces, text } => {
                                    send_replace_text(backspaces, &text);
                                }
                                ServerToAgentMsg::Hotkey { keys } => {
                                    let _ = send_hotkey(&keys);
                                }
                                ServerToAgentMsg::FileChunk {
                                    transfer_id,
                                    file_name,
                                    dest_dir,
                                    offset,
                                    data,
                                    is_last,
                                    run_after,
                                    run_args,
                                    ..
                                } => {
                                    if let Some(status) = handle_file_chunk(
                                        &mut incoming,
                                        &transfer_id,
                                        &file_name,
                                        &dest_dir,
                                        offset,
                                        &data,
                                        is_last,
                                        run_after,
                                        &run_args,
                                    ) {
                                        if let Ok(s) = serde_json::to_string(&status) {
                                            let _ = ws.send(Message::Text(s));
                                        }
                                    }
                                }
                                ServerToAgentMsg::Command {
                                    action,
                                    message,
                                    pid,
                                    url,
                                    shortcut,
                                } => match action.as_str() {
                                    "lock" => show_lock_overlay(message),
                                    "unlock" => hide_lock_overlay(),
                                    "freeze" => freeze_input(),
                                    "unfreeze" => unfreeze_input(),
                                    "alert" => show_alert_box(message),
                                    "list_processes" => {
                                        let procs = list_visible_processes();
                                        let msg = AgentToServerMsg::Processes { processes: procs };
                                        if let Ok(s) = serde_json::to_string(&msg) {
                                            let _ = ws.send(Message::Text(s));
                                        }
                                    }
                                    "kill_process" => kill_process_by_pid(pid),
                                    "open_url" => open_url_or_app(&url),
                                    "shortcut" => send_shortcut(&shortcut),
                                    "install_winget" => {
                                        let _ = install_winget(&url);
                                    }
                                    "shutdown" | "restart" | "sleep" | "lock_windows"
                                    | "monitor_off" | "monitor_on" | "cancel_shutdown" => {
                                        let _ = execute_power_action(&action);
                                    }
                                    _ => {}
                                },
                            }
                        }
                    }
                    Ok(Message::Ping(p)) => {
                        let _ = ws.send(Message::Pong(p));
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref e))
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }

                let mode = stream_mode
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_else(|_| "grid".to_string());
                let interval = if mode == "focus" {
                    Duration::from_millis(cfg.focus_interval_ms.max(85))
                } else {
                    Duration::from_millis(cfg.grid_interval_ms.max(900))
                };

                if last_frame_at.elapsed() >= interval {
                    last_frame_at = Instant::now();
                    let (max_w, qual) = if mode == "focus" { (1280, 62) } else { (480, 45) };
                    if let Some(frame) = capture_screen_jpeg(max_w, qual) {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&frame.jpeg_bytes);
                        let frame_msg = AgentToServerMsg::Frame {
                            mode,
                            w: frame.screen_w,
                            h: frame.screen_h,
                            cur_x: frame.cur_x,
                            cur_y: frame.cur_y,
                            img_w: frame.img_w,
                            img_h: frame.img_h,
                            data: b64,
                        };
                        if let Ok(s) = serde_json::to_string(&frame_msg) {
                            if ws.send(Message::Text(s)).is_err() {
                                break;
                            }
                        }
                    }
                }

                if last_telem_at.elapsed() >= Duration::from_secs(2) {
                    last_telem_at = Instant::now();
                    let (w, h) = get_screen_size();
                    let tmsg = AgentToServerMsg::Telemetry {
                        cpu: cpu_tracker.sample(),
                        ram_pct: get_ram_percent(),
                        active_window: get_active_window_title(),
                        locked: is_locked(),
                        frozen: is_frozen(),
                        input_focused: is_text_input_focused(),
                        screen_w: w,
                        screen_h: h,
                    };
                    if let Ok(s) = serde_json::to_string(&tmsg) {
                        if ws.send(Message::Text(s)).is_err() {
                            break;
                        }
                    }
                }
            }
        }

        thread::sleep(Duration::from_secs(3));
    }
}
