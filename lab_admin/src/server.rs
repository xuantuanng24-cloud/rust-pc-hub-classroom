use crate::state::{
    decode_jpeg_to_rgba, LiveAgentState, LiveFrame, SessionIdentity, SharedState, HOST_PC_ID,
};
use base64::Engine;
use chrono::{DateTime, Local};
use lab_shared::win_control::{
    capture_screen_jpeg, get_clipboard_text, handle_mouse_abs, handle_mouse_button_here,
    handle_mouse_rel, handle_mouse_scroll, has_active_caret, is_text_input_focused,
    list_visible_processes, pack_s25f_binary_frame, send_hotkey, send_replace_text,
    set_clipboard_text,
};
use lab_shared::{AgentConfigFile, AgentToServerMsg, MachineRecord, ServerToAgentMsg};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::Message;

const INDEX_HTML: &str = include_str!("../web/index.html");
const MANIFEST_JSON: &str = include_str!("../web/manifest.json");
const SW_JS: &str = include_str!("../web/sw.js");
const STYLES_CSS: &str = include_str!("../web/styles.css");
const APP_JS: &str = include_str!("../web/app.js");
const ICON_192: &[u8] = include_bytes!("../web/icons/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../web/icons/icon-512.png");
const ICON_MASKABLE_512: &[u8] = include_bytes!("../web/icons/icon-maskable-512.png");

pub fn start_embedded_server(state: SharedState) {
    thread::spawn(move || {
        let port = {
            let st = state.lock().unwrap();
            st.config.port
        };

        let bind_addr = format!("0.0.0.0:{}", port);
        let listener = match TcpListener::bind(&bind_addr) {
            Ok(l) => {
                let mut st = state.lock().unwrap();
                st.server_running = true;
                st.server_error = None;
                l
            }
            Err(e) => {
                let mut st = state.lock().unwrap();
                st.server_running = false;
                st.server_error = Some(format!("Không mở được cổng {}: {}", port, e));
                return;
            }
        };

        for stream in listener.incoming() {
            if let Ok(sock) = stream {
                let st_clone = state.clone();
                thread::spawn(move || {
                    handle_connection(sock, st_clone);
                });
            }
        }
    });
}

fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Ok(h1), Ok(h2)) = (
                std::str::from_utf8(&bytes[i + 1..i + 3]),
                std::str::from_utf8(&bytes[i + 1..i + 3]),
            ) {
                let _ = h2;
                if let Ok(val) = u8::from_str_radix(h1, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_query_params(uri: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(idx) = uri.find('?') {
        for pair in uri[idx + 1..].split('&') {
            if pair.is_empty() {
                continue;
            }
            if let Some(eq) = pair.find('=') {
                map.insert(url_decode(&pair[..eq]), url_decode(&pair[eq + 1..]));
            } else {
                map.insert(url_decode(pair), String::new());
            }
        }
    }
    map
}

fn handle_connection(mut stream: TcpStream, state: SharedState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut peek_buf = [0u8; 2048];
    let n = match stream.peek(&mut peek_buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let head_str = String::from_utf8_lossy(&peek_buf[..n]).to_string();
    let lower = head_str.to_ascii_lowercase();
    let is_ws = lower.contains("upgrade: websocket");

    if is_ws {
        let first_line = head_str.lines().next().unwrap_or("");
        let uri = first_line.split_whitespace().nth(1).unwrap_or("/");
        if uri.starts_with("/ws/mobile") {
            handle_mobile_websocket(stream, state);
        } else {
            handle_agent_websocket(stream, state);
        }
    } else {
        handle_http_request(&mut stream, state);
    }
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    params: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> Option<ParsedHttpRequest> {
    let mut raw = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let header_end;

    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 64 * 1024 {
            return None;
        }
    }

    let head_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = head_str.split("\r\n");
    let first_line = lines.next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let uri = parts.next().unwrap_or("/");
    let path = uri.split('?').next().unwrap_or("/").to_string();
    let params = parse_query_params(uri);

    let mut headers = HashMap::new();
    for line in lines {
        if let Some(colon) = line.find(':') {
            headers.insert(
                line[..colon].trim().to_ascii_lowercase(),
                line[colon + 1..].trim().to_string(),
            );
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(128 * 1024 * 1024);

    let mut body = raw[header_end..].to_vec();
    while body.len() < content_len {
        let remaining = content_len - body.len();
        let to_read = remaining.min(chunk.len());
        let n = stream.read(&mut chunk[..to_read]).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    Some(ParsedHttpRequest {
        method,
        path,
        params,
        headers,
        body,
    })
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &str,
    body: &[u8],
) {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\n{}Connection: close\r\n\r\n",
        status,
        content_type,
        body.len(),
        extra_headers
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn write_json(stream: &mut TcpStream, status: &str, val: Value) {
    let body = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
    write_http_response(
        stream,
        status,
        "application/json; charset=utf-8",
        "Cache-Control: no-store\r\n",
        &body,
    );
}

fn write_json_err(stream: &mut TcpStream, status: &str, msg: &str) {
    write_json(stream, status, json!({ "ok": false, "detail": msg }));
}

fn extract_client_ip(stream: &TcpStream, headers: &HashMap<String, String>) -> String {
    if let Some(cf) = headers.get("cf-connecting-ip") {
        return cf.clone();
    }
    if let Some(xff) = headers.get("x-forwarded-for") {
        if let Some(first) = xff.split(',').next() {
            return first.trim().to_string();
        }
    }
    stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "unknown".to_string())
}

fn extract_bearer_token(req: &ParsedHttpRequest) -> Option<String> {
    if let Some(auth) = req.headers.get("authorization") {
        let lower = auth.to_ascii_lowercase();
        if lower.starts_with("bearer ") {
            return Some(auth[7..].trim().to_string());
        }
    }
    if let Some(tok) = req.params.get("token") {
        if !tok.is_empty() {
            return Some(tok.clone());
        }
    }
    None
}

fn resolve_mobile_identity(req: &ParsedHttpRequest, state: &SharedState) -> Option<SessionIdentity> {
    let tok = extract_bearer_token(req)?;
    let st = state.lock().unwrap();
    st.resolve_session_identity(&tok)
}

fn handle_http_request(stream: &mut TcpStream, state: SharedState) {
    let Some(req) = read_http_request(stream) else {
        return;
    };

    if req.method == "OPTIONS" {
        write_http_response(stream, "204 No Content", "text/plain", "", &[]);
        return;
    }

    // 1. Static Embedded PWA Assets (No auth required so S25 Ultra can load app shell)
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http_response(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                "Cache-Control: no-cache\r\n",
                INDEX_HTML.as_bytes(),
            );
            return;
        }
        ("GET", "/manifest.json") => {
            write_http_response(
                stream,
                "200 OK",
                "application/manifest+json; charset=utf-8",
                "Cache-Control: no-cache\r\n",
                MANIFEST_JSON.as_bytes(),
            );
            return;
        }
        ("GET", "/sw.js") => {
            write_http_response(
                stream,
                "200 OK",
                "application/javascript; charset=utf-8",
                "Cache-Control: no-cache, no-store, must-revalidate\r\n",
                SW_JS.as_bytes(),
            );
            return;
        }
        ("GET", "/static/styles.css") => {
            write_http_response(
                stream,
                "200 OK",
                "text/css; charset=utf-8",
                "Cache-Control: no-cache\r\n",
                STYLES_CSS.as_bytes(),
            );
            return;
        }
        ("GET", "/static/app.js") => {
            write_http_response(
                stream,
                "200 OK",
                "application/javascript; charset=utf-8",
                "Cache-Control: no-cache\r\n",
                APP_JS.as_bytes(),
            );
            return;
        }
        ("GET", "/static/icons/icon-192.png") => {
            write_http_response(stream, "200 OK", "image/png", "", ICON_192);
            return;
        }
        ("GET", "/static/icons/icon-512.png") => {
            write_http_response(stream, "200 OK", "image/png", "", ICON_512);
            return;
        }
        ("GET", "/static/icons/icon-maskable-512.png") => {
            write_http_response(stream, "200 OK", "image/png", "", ICON_MASKABLE_512);
            return;
        }
        _ => {}
    }

    // 2. Branch Agent Deployment Endpoints (Authenticated by Agent Token)
    if req.path.starts_with("/agent-download/") {
        handle_agent_download(stream, &req, state);
        return;
    }

    // 2b. Android APK Self-Updater & Direct Download (No auth required for initial APK install)
    if req.method == "GET" && req.path == "/api/android/version" {
        let base_dir = { state.lock().unwrap().base_dir.clone() };
        let apk_path = base_dir.join("RustPCHub.apk");
        let ver_path = base_dir.join("apk_version.json");
        let available = apk_path.is_file();
        let (version_code, version_name, notes) = if ver_path.is_file() {
            let v: Value = fs::read_to_string(&ver_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            (
                v["versionCode"].as_u64().unwrap_or(1),
                v["versionName"].as_str().unwrap_or("1.0.0").to_string(),
                v["notes"]
                    .as_str()
                    .unwrap_or("Bản cập nhật mới từ Rust PC Hub")
                    .to_string(),
            )
        } else {
            (1, "1.0.0".to_string(), "Bản cài đặt Android APK đầu tiên".to_string())
        };
        let size = apk_path.metadata().map(|m| m.len()).unwrap_or(0);
        write_json(
            stream,
            "200 OK",
            json!({
                "ok": true,
                "available": available,
                "versionCode": version_code,
                "versionName": version_name,
                "size": size,
                "notes": notes
            }),
        );
        return;
    }

    if req.method == "GET" && req.path == "/api/android/app.apk" {
        let base_dir = { state.lock().unwrap().base_dir.clone() };
        let apk_path = base_dir.join("RustPCHub.apk");
        if apk_path.is_file() {
            if let Ok(file) = File::open(&apk_path) {
                let meta_len = file.metadata().map(|m| m.len()).unwrap_or(0);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.android.package-archive\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"RustPCHub.apk\"\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    meta_len
                );
                let _ = stream.write_all(header.as_bytes());
                let mut reader = BufReader::new(file);
                let mut buf = [0u8; 65536];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if stream.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                return;
            }
        }
        write_json_err(stream, "404 Not Found", "Chưa có file RustPCHub.apk trong thư mục dist.");
        return;
    }

    // 3. Mobile Login & Self-Registration
    if req.method == "POST" && req.path == "/api/auth/register" {
        let body_json: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let full_name = body_json["full_name"].as_str().unwrap_or("");
        let username = body_json["username"].as_str().unwrap_or("");
        let password = body_json["password"].as_str().unwrap_or("");
        let phone = body_json["phone"].as_str().unwrap_or("");

        let mut st = state.lock().unwrap();
        match st.register_internal_account(full_name, username, password, phone) {
            Ok(acc) => {
                let token = st.issue_session_token_for(&acc.username, &acc.role);
                let pc_name = st.host_name.clone();
                let mac = st.host_mac.clone();
                drop(st);
                write_json(
                    stream,
                    "200 OK",
                    json!({
                        "ok": true,
                        "message": "Đăng ký tài khoản thành công!",
                        "token": token,
                        "role": acc.role,
                        "username": acc.username,
                        "full_name": acc.full_name,
                        "phone": acc.phone,
                        "pc_name": pc_name,
                        "mac": mac
                    }),
                );
            }
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/auth/login" {
        let body_json: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let code = body_json["access_code"].as_str().unwrap_or("");
        let req_user = body_json["username"].as_str().unwrap_or("");
        let req_pass = body_json["password"].as_str().unwrap_or("");
        let client_ip = extract_client_ip(stream, &req.headers);

        let mut st = state.lock().unwrap();
        if !req_user.trim().is_empty() {
            match st.login_with_credentials(req_user, req_pass, &client_ip) {
                Ok((token, ident, phone)) => {
                    let pc_name = st.host_name.clone();
                    let mac = st.host_mac.clone();
                    drop(st);
                    write_json(
                        stream,
                        "200 OK",
                        json!({
                            "ok": true,
                            "token": token,
                            "role": ident.role,
                            "username": ident.username,
                            "full_name": ident.full_name,
                            "phone": phone.unwrap_or_default(),
                            "pc_name": pc_name,
                            "mac": mac
                        }),
                    );
                }
                Err(msg) => write_json_err(stream, "401 Unauthorized", &msg),
            }
            return;
        }

        match st.verify_mobile_access(code, &client_ip) {
            Ok(token) => {
                let pc_name = st.host_name.clone();
                let mac = st.host_mac.clone();
                let admin_u = st.config.admin_username.clone();
                st.log_account_activity(
                    &admin_u,
                    "Quản trị viên",
                    "ĐĂNG NHẬP PIN",
                    &client_ip,
                    "Đăng nhập bằng mã PIN / Admin",
                );
                drop(st);
                write_json(
                    stream,
                    "200 OK",
                    json!({
                        "ok": true,
                        "token": token,
                        "role": "admin",
                        "username": admin_u,
                        "full_name": "Quản trị viên",
                        "pc_name": pc_name,
                        "mac": mac
                    }),
                );
            }
            Err(msg) => {
                write_json_err(stream, "401 Unauthorized", &msg);
            }
        }
        return;
    }

    // All remaining /api/* endpoints require valid session token
    let Some(actor) = resolve_mobile_identity(&req, &state) else {
        write_json_err(stream, "401 Unauthorized", "Phiên đăng nhập hết hạn hoặc không hợp lệ.");
        return;
    };

    // 4. Auth Verify & Change PIN
    if req.method == "GET" && req.path == "/api/auth/verify" {
        let st = state.lock().unwrap();
        write_json(
            stream,
            "200 OK",
            json!({
                "ok": true,
                "pc_name": st.host_name,
                "username": actor.username,
                "full_name": actor.full_name,
                "role": actor.role,
                "mac": st.host_mac
            }),
        );
        return;
    }

    if req.method == "POST" && req.path == "/api/auth/change-pin" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được đổi Mã PIN.");
            return;
        }
        let body_json: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let cur = body_json["current_pin"].as_str().unwrap_or("");
        let new_pin = body_json["new_pin"].as_str().unwrap_or("");
        let mut st = state.lock().unwrap();
        match st.change_mobile_pin(cur, new_pin) {
            Ok(new_tok) => write_json(
                stream,
                "200 OK",
                json!({
                    "ok": true,
                    "message": "Đã đổi mã PIN điện thoại thành công!",
                    "token": new_tok
                }),
            ),
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    // 5. PC Room & Multi-Machine APIs
    if req.method == "GET" && req.path == "/api/rooms" {
        let st = state.lock().unwrap();
        write_json(stream, "200 OK", json!({ "ok": true, "rooms": st.db.rooms }));
        return;
    }

    if req.method == "GET" && req.path == "/api/machines" {
        let st = state.lock().unwrap();
        let mut machines = Vec::new();
        if actor.role == "admin" {
            machines.push(json!({
                "id": HOST_PC_ID,
                "name": format!("{} (Máy chủ Hub)", st.host_name),
                "ip": st.server_ip,
                "mac": st.host_mac,
                "room_id": "all",
                "seat": 0,
                "is_host": true,
                "online": true,
                "locked": false,
                "frozen": false,
                "cpu": st.host_cpu,
                "ram_pct": st.host_ram,
                "active_window": if st.host_window.is_empty() { "Desktop" } else { &st.host_window },
                "screen_w": st.host_screen_w,
                "screen_h": st.host_screen_h,
                "thumbnail": st.host_thumb_b64
            }));
        }

        let mut list: Vec<&MachineRecord> = st.db.machines.values().collect();
        list.sort_by(|a, b| {
            let a_on = st.live_agents.get(&a.id).map(|x| x.online).unwrap_or(false);
            let b_on = st.live_agents.get(&b.id).map(|x| x.online).unwrap_or(false);
            b_on.cmp(&a_on).then_with(|| a.name.cmp(&b.name))
        });

        for m in list {
            if let Some(a) = st.live_agents.get(&m.id) {
                let thumb = a
                    .latest_frame
                    .as_ref()
                    .map(|f| {
                        format!(
                            "data:image/jpeg;base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(&f.raw_jpeg)
                        )
                    })
                    .unwrap_or_default();
                machines.push(json!({
                    "id": m.id,
                    "name": m.name,
                    "ip": m.ip,
                    "mac": if a.mac.is_empty() { &m.mac } else { &a.mac },
                    "room_id": m.room_id,
                    "seat": m.seat,
                    "is_host": false,
                    "online": a.online,
                    "locked": a.locked,
                    "frozen": a.frozen,
                    "cpu": a.cpu,
                    "ram_pct": a.ram_pct,
                    "active_window": if a.active_window.is_empty() { "Desktop" } else { &a.active_window },
                    "screen_w": a.screen_w,
                    "screen_h": a.screen_h,
                    "thumbnail": thumb
                }));
            } else {
                machines.push(json!({
                    "id": m.id,
                    "name": m.name,
                    "ip": m.ip,
                    "mac": m.mac,
                    "room_id": m.room_id,
                    "seat": m.seat,
                    "is_host": false,
                    "online": false,
                    "locked": false,
                    "frozen": false,
                    "cpu": 0,
                    "ram_pct": 0,
                    "active_window": "",
                    "screen_w": 0,
                    "screen_h": 0,
                    "thumbnail": ""
                }));
            }
        }

        write_json(
            stream,
            "200 OK",
            json!({ "ok": true, "rooms": st.db.rooms, "machines": machines }),
        );
        return;
    }

    if req.method == "GET" && req.path == "/api/accounts" {
        let st = state.lock().unwrap();
        if actor.role != "admin" {
            let own: Vec<Value> = st
                .accounts
                .iter()
                .filter(|a| a.username.eq_ignore_ascii_case(&actor.username))
                .map(|a| {
                    json!({
                        "id": a.id,
                        "full_name": a.full_name,
                        "username": a.username,
                        "phone": a.phone,
                        "role": a.role,
                        "created_at": a.created_at,
                        "last_login": a.last_login
                    })
                })
                .collect();
            write_json(
                stream,
                "200 OK",
                json!({ "ok": true, "is_admin": false, "accounts": own, "activity_logs": [] }),
            );
            return;
        }
        let list: Vec<Value> = st
            .accounts
            .iter()
            .map(|a| {
                json!({
                    "id": a.id,
                    "full_name": a.full_name,
                    "username": a.username,
                    "phone": a.phone,
                    "role": a.role,
                    "created_at": a.created_at,
                    "last_login": a.last_login
                })
            })
            .collect();
        write_json(
            stream,
            "200 OK",
            json!({
                "ok": true,
                "is_admin": true,
                "accounts": list,
                "activity_logs": st.account_activities
            }),
        );
        return;
    }

    if req.method == "GET" && req.path == "/api/admin/account-notes" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được xem thư mục ghi chú hoạt động.");
            return;
        }
        let filter_user = req.params.get("username").map(|s| s.trim()).unwrap_or("");
        let st = state.lock().unwrap();
        let logs: Vec<_> = st
            .account_activities
            .iter()
            .filter(|e| filter_user.is_empty() || e.username.eq_ignore_ascii_case(filter_user))
            .cloned()
            .collect();
        write_json(stream, "200 OK", json!({ "ok": true, "logs": logs }));
        return;
    }

    if req.method == "GET" && req.path == "/api/machine/notes" {
        let machine_id = req.params.get("machine_id").map(|s| s.trim()).unwrap_or("");
        let st = state.lock().unwrap();
        if machine_id.is_empty() || machine_id == "all" {
            let mut all_notes = Vec::new();
            for list in st.machine_notes.values() {
                all_notes.extend(list.clone());
            }
            write_json(stream, "200 OK", json!({ "ok": true, "notes": all_notes }));
        } else {
            let list = st.machine_notes.get(machine_id).cloned().unwrap_or_default();
            write_json(stream, "200 OK", json!({ "ok": true, "notes": list }));
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/notes/save" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let machine_id = body["machine_id"].as_str().unwrap_or("").trim();
        let note_id = body["note_id"].as_str();
        let info = body["info"].as_str().unwrap_or("");
        let status = body["status"].as_str().unwrap_or("Bình thường");
        let scheduled_date = body["scheduled_date"].as_str().unwrap_or("");
        let parts_note = body["parts_note"].as_str().unwrap_or("");

        if machine_id.is_empty() {
            write_json_err(stream, "400 Bad Request", "Thiếu mã máy (machine_id).");
            return;
        }
        if info.trim().is_empty() && parts_note.trim().is_empty() {
            write_json_err(stream, "400 Bad Request", "Vui lòng nhập thông tin hoặc ghi chú bảo trì/linh kiện.");
            return;
        }

        let mut st = state.lock().unwrap();
        let saved = st.upsert_machine_note(
            machine_id,
            note_id,
            info,
            status,
            scheduled_date,
            parts_note,
            &actor.username,
            &actor.full_name,
        );
        write_json(
            stream,
            "200 OK",
            json!({ "ok": true, "message": "Đã lưu ghi chú bảo trì máy!", "note": saved }),
        );
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/notes/delete" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let machine_id = body["machine_id"].as_str().unwrap_or("").trim();
        let note_id = body["note_id"].as_str().unwrap_or("").trim();
        let mut st = state.lock().unwrap();
        if st.delete_machine_note(machine_id, note_id, &actor.username, &actor.full_name) {
            write_json(stream, "200 OK", json!({ "ok": true, "message": "Đã xóa ghi chú máy." }));
        } else {
            write_json_err(stream, "404 Not Found", "Không tìm thấy ghi chú này.");
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/add" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let room_id = body["room_id"].as_str().unwrap_or("room-01");
        let name = body["name"].as_str().unwrap_or("");
        let ip = body["ip"].as_str().unwrap_or("");
        let mac = body["mac"].as_str().unwrap_or("");
        let seat = body["seat"].as_u64().unwrap_or(0) as u32;
        let note = body["note"].as_str().unwrap_or("");

        let mut st = state.lock().unwrap();
        match st.add_or_update_machine(room_id, name, ip, mac, seat, note) {
            Ok(rec) => {
                st.log_account_activity(
                    &actor.username,
                    &actor.full_name,
                    "THÊM / CẬP NHẬT MÁY",
                    &rec.name,
                    &format!("IP: {} | Phòng: {} | Ghế {}", rec.ip, rec.room_id, rec.seat),
                );
                write_json(
                    stream,
                    "200 OK",
                    json!({
                        "ok": true,
                        "message": format!("Đã thêm {} (Vị trí Máy {}) vào phòng.", rec.name, rec.seat),
                        "machine": rec
                    }),
                )
            }
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/delete" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let machine_id = body["machine_id"].as_str().unwrap_or("");
        let mut st = state.lock().unwrap();
        if st.db.machines.remove(machine_id).is_some() {
            st.save_db();
            st.add_audit("XÓA MÁY", machine_id, "Đã xóa khỏi danh sách phòng máy");
            st.log_account_activity(
                &actor.username,
                &actor.full_name,
                "XÓA MÁY",
                machine_id,
                "Xóa máy khỏi phòng",
            );
            write_json(stream, "200 OK", json!({ "ok": true, "message": "Đã xóa máy khỏi phòng." }));
        } else {
            write_json_err(stream, "404 Not Found", "Không tìm thấy máy này.");
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/push-file" {
        let machine_id = req.params.get("machine_id").map(|s| s.trim()).unwrap_or("");
        let room_id = req.params.get("room_id").map(|s| s.trim()).unwrap_or("");
        let file_name = req.params.get("name").map(|s| s.as_str()).unwrap_or("file.bin");
        let dest_dir = req.params.get("dest_dir").map(|s| s.as_str()).unwrap_or("");
        let run_after = req.params.get("run_after").map(|s| s == "1" || s == "true").unwrap_or(false);
        let run_args = req.params.get("run_args").map(|s| s.as_str()).unwrap_or("");

        let mut st = state.lock().unwrap();
        let targets: Vec<String> = if !machine_id.is_empty() {
            vec![machine_id.to_string()]
        } else if !room_id.is_empty() {
            st.db
                .machines
                .values()
                .filter(|m| room_id == "all" || m.room_id == room_id)
                .map(|m| m.id.clone())
                .collect()
        } else {
            Vec::new()
        };

        match st.push_file_to_targets(targets, file_name, req.body.clone(), dest_dir, run_after, run_args) {
            Ok(msg) => {
                st.log_account_activity(
                    &actor.username,
                    &actor.full_name,
                    "ĐẨY FILE / CÀI PHẦN MỀM",
                    if machine_id.is_empty() { room_id } else { machine_id },
                    &format!("File: {} | {}", file_name, msg),
                );
                write_json(stream, "200 OK", json!({ "ok": true, "message": msg }))
            }
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    if req.method == "GET" && req.path == "/api/machine/thumb" {
        let machine_id = req.params.get("machine_id").map(|s| s.as_str()).unwrap_or(HOST_PC_ID);
        if machine_id == HOST_PC_ID {
            if actor.role != "admin" {
                write_json_err(stream, "403 Forbidden", "Không có quyền xem màn hình Máy chủ Admin.");
                return;
            }
            if let Some(frame) = capture_screen_jpeg(400, 50) {
                write_http_response(
                    stream,
                    "200 OK",
                    "image/jpeg",
                    "Cache-Control: no-store\r\n",
                    &frame.jpeg_bytes,
                );
                return;
            }
        } else {
            let jpeg_opt = {
                let st = state.lock().unwrap();
                st.live_agents
                    .get(machine_id)
                    .and_then(|a| a.latest_frame.as_ref().map(|f| f.raw_jpeg.clone()))
            };
            if let Some(bytes) = jpeg_opt {
                write_http_response(
                    stream,
                    "200 OK",
                    "image/jpeg",
                    "Cache-Control: no-store\r\n",
                    &bytes,
                );
                return;
            }
        }
        write_http_response(stream, "204 No Content", "text/plain", "", &[]);
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/command" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let machine_id = body["machine_id"].as_str().unwrap_or(HOST_PC_ID);
        if actor.role != "admin" && (machine_id == HOST_PC_ID || machine_id.is_empty()) {
            write_json_err(
                stream,
                "403 Forbidden",
                "Chỉ tài khoản Admin mới được điều khiển Máy chủ (HOST-PC). Bạn chỉ được phép điều khiển các phòng máy khác.",
            );
            return;
        }
        let action = body["action"].as_str().unwrap_or("");
        let message = body["message"].as_str().unwrap_or("");
        let pid = body["pid"].as_u64().unwrap_or(0) as u32;
        let url = body["url"].as_str().unwrap_or("");
        let shortcut = body["shortcut"].as_str().unwrap_or("");

        let mut st = state.lock().unwrap();
        match st.dispatch_command_to_target(machine_id, action, message, pid, url, shortcut) {
            Ok(msg) => {
                st.log_account_activity(
                    &actor.username,
                    &actor.full_name,
                    &format!("LỆNH MÁY ({})", action),
                    machine_id,
                    &msg,
                );
                write_json(stream, "200 OK", json!({ "ok": true, "message": msg }))
            }
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/room/command" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let room_id = body["room_id"].as_str().unwrap_or("all");
        let action = body["action"].as_str().unwrap_or("");
        let message = body["message"].as_str().unwrap_or("");
        let url = body["url"].as_str().unwrap_or("");

        let mut st = state.lock().unwrap();
        match st.dispatch_room_command(room_id, action, message, url) {
            Ok(msg) => {
                st.log_account_activity(
                    &actor.username,
                    &actor.full_name,
                    &format!("LỆNH CẢ PHÒNG ({})", action),
                    room_id,
                    &msg,
                );
                write_json(stream, "200 OK", json!({ "ok": true, "message": msg }))
            }
            Err(e) => write_json_err(stream, "400 Bad Request", &e),
        }
        return;
    }

    if req.method == "GET" && req.path == "/api/machine/processes" {
        let machine_id = req
            .params
            .get("machine_id")
            .map(|s| s.as_str())
            .unwrap_or(HOST_PC_ID);
        if machine_id == HOST_PC_ID {
            if actor.role != "admin" {
                write_json_err(stream, "403 Forbidden", "Không có quyền xem tiến trình Máy chủ Admin.");
                return;
            }
            let procs = list_visible_processes();
            write_json(stream, "200 OK", json!({ "ok": true, "processes": procs }));
        } else {
            let procs = {
                let st = state.lock().unwrap();
                let _ = st.send_to_agent(
                    machine_id,
                    ServerToAgentMsg::Command {
                        action: "list_processes".to_string(),
                        message: String::new(),
                        pid: 0,
                        url: String::new(),
                        shortcut: String::new(),
                    },
                );
                st.live_agents
                    .get(machine_id)
                    .map(|a| a.processes.clone())
                    .unwrap_or_default()
            };
            write_json(stream, "200 OK", json!({ "ok": true, "processes": procs }));
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/machine/input" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let machine_id = body["machine_id"].as_str().unwrap_or(HOST_PC_ID);
        if actor.role != "admin" && (machine_id == HOST_PC_ID || machine_id.is_empty()) {
            write_json_err(
                stream,
                "403 Forbidden",
                "Chỉ tài khoản Admin mới được nhập liệu trên Máy chủ (HOST-PC).",
            );
            return;
        }
        let mtype = body["type"].as_str().unwrap_or("");
        if mtype == "key_replace" {
            let bs = body["backspaces"].as_u64().unwrap_or(0) as u32;
            let text = body["text"].as_str().unwrap_or("");
            if machine_id == HOST_PC_ID {
                send_replace_text(bs, text);
            } else {
                let st = state.lock().unwrap();
                st.send_to_agent(
                    machine_id,
                    ServerToAgentMsg::KeyReplace {
                        backspaces: bs,
                        text: text.to_string(),
                    },
                );
            }
        } else if mtype == "key_hotkey" {
            let keys: Vec<String> = body["keys"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if machine_id == HOST_PC_ID {
                let _ = send_hotkey(&keys);
            } else {
                let st = state.lock().unwrap();
                st.send_to_agent(machine_id, ServerToAgentMsg::Hotkey { keys });
            }
        }
        write_json(stream, "200 OK", json!({ "ok": true }));
        return;
    }

    // 6. Host Clipboard
    if req.method == "GET" && req.path == "/api/clipboard" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ Admin mới được truy cập clipboard Máy chủ.");
            return;
        }
        let txt = get_clipboard_text();
        write_json(stream, "200 OK", json!({ "ok": true, "text": txt }));
        return;
    }
    if req.method == "POST" && req.path == "/api/clipboard" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ Admin mới được ghi clipboard Máy chủ.");
            return;
        }
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let txt = body["text"].as_str().unwrap_or("");
        let ok = set_clipboard_text(txt);
        write_json(
            stream,
            "200 OK",
            json!({
                "ok": ok,
                "message": if ok { "Đã chép vào Clipboard máy chủ." } else { "Không mở được Clipboard." }
            }),
        );
        return;
    }

    // 7. Host File Explorer
    if req.method == "GET" && req.path == "/api/files/roots" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được truy cập tệp tin trên Máy chủ.");
            return;
        }
        write_json(stream, "200 OK", json!({ "ok": true, "roots": list_file_roots() }));
        return;
    }

    if req.method == "GET" && req.path == "/api/files/list" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được truy cập tệp tin trên Máy chủ.");
            return;
        }
        let target = req.params.get("path").map(|s| s.as_str());
        match list_directory(target) {
            Ok(val) => write_json(stream, "200 OK", val),
            Err(msg) => write_json_err(stream, "400 Bad Request", &msg),
        }
        return;
    }

    if req.method == "GET" && req.path == "/api/files/download" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được tải tệp từ Máy chủ.");
            return;
        }
        let Some(p) = req.params.get("path") else {
            write_json_err(stream, "400 Bad Request", "Thiếu đường dẫn tệp.");
            return;
        };
        let target = PathBuf::from(p);
        if !target.is_file() {
            write_json_err(stream, "404 Not Found", "Tệp không tồn tại.");
            return;
        }
        let fname = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download.bin")
            .replace('"', "");
        if let Ok(file) = File::open(&target) {
            let meta_len = file.metadata().map(|m| m.len()).unwrap_or(0);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"{}\"\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
                meta_len, fname
            );
            let _ = stream.write_all(header.as_bytes());
            let mut reader = BufReader::new(file);
            let mut buf = [0u8; 65536];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if stream.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
        return;
    }

    if req.method == "POST" && req.path == "/api/files/upload" {
        if actor.role != "admin" {
            write_json_err(stream, "403 Forbidden", "Chỉ tài khoản Admin mới được tải tệp lên Máy chủ.");
            return;
        }
        let dir_param = req.params.get("dir").map(|s| s.trim()).unwrap_or("");
        let raw_name = req
            .params
            .get("name")
            .map(|s| s.as_str())
            .unwrap_or("upload.bin");
        let safe_name = Path::new(raw_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("upload.bin")
            .to_string();

        let dest_dir = if dir_param.is_empty() {
            let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
            let d = PathBuf::from(home).join("Downloads").join("S25_Uploads");
            let _ = fs::create_dir_all(&d);
            d
        } else {
            PathBuf::from(dir_param)
        };

        if !dest_dir.is_dir() {
            write_json_err(stream, "400 Bad Request", "Thư mục đích không hợp lệ.");
            return;
        }

        let mut dest_file = dest_dir.join(&safe_name);
        if dest_file.exists() {
            let stem = dest_file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("upload");
            let ext = dest_file
                .extension()
                .and_then(|s| s.to_str())
                .map(|e| format!(".{}", e))
                .unwrap_or_default();
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            dest_file = dest_dir.join(format!("{}_{}{}", stem, ts, ext));
        }

        match fs::write(&dest_file, &req.body) {
            Ok(()) => {
                let mut st = state.lock().unwrap();
                st.add_audit("TẢI TỆP LÊN", &safe_name, &dest_file.display().to_string());
                write_json(
                    stream,
                    "200 OK",
                    json!({
                        "ok": true,
                        "message": format!("Đã lưu {} vào máy chủ!", safe_name),
                        "size": req.body.len()
                    }),
                );
            }
            Err(e) => write_json_err(stream, "500 Internal Server Error", &format!("Lỗi lưu tệp: {}", e)),
        }
        return;
    }

    write_json_err(stream, "404 Not Found", "API không tồn tại.");
}

fn list_file_roots() -> Vec<Value> {
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("USERPROFILE") {
        let hp = PathBuf::from(&home);
        for (lbl, sub) in [
            ("Màn hình (Desktop)", "Desktop"),
            ("Tài liệu (Documents)", "Documents"),
            ("Tải xuống (Downloads)", "Downloads"),
        ] {
            let p = hp.join(sub);
            if p.exists() {
                roots.push(json!({ "label": lbl, "path": p.to_string_lossy() }));
            }
        }
        roots.push(json!({ "label": "Thư mục cá nhân", "path": hp.to_string_lossy() }));
    }
    for letter in b'C'..=b'Z' {
        let drv = format!("{}:\\", letter as char);
        if Path::new(&drv).exists() {
            roots.push(json!({ "label": format!("Ổ đĩa {}:", letter as char), "path": drv }));
        }
    }
    roots
}

fn list_directory(target_path: Option<&str>) -> Result<Value, String> {
    let base = match target_path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".to_string())),
    };
    if !base.exists() {
        return Err("Đường dẫn không tồn tại.".to_string());
    }
    let dir = if base.is_dir() {
        base
    } else {
        base.parent().unwrap_or(&base).to_path_buf()
    };

    let entries = fs::read_dir(&dir).map_err(|e| format!("Không thể mở thư mục: {}", e))?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let name = entry.file_name().to_string_lossy().to_string();
        let path_str = entry.path().to_string_lossy().to_string();
        let size = if is_dir { 0 } else { meta.len() };
        let modified = meta
            .modified()
            .ok()
            .map(|t| {
                let dt: DateTime<Local> = t.into();
                dt.format("%d/%m/%Y %H:%M").to_string()
            })
            .unwrap_or_default();

        let item = json!({
            "name": name,
            "path": path_str,
            "is_dir": is_dir,
            "size": size,
            "modified": modified
        });
        if is_dir {
            dirs.push((name.to_ascii_lowercase(), item));
        } else {
            files.push((name.to_ascii_lowercase(), item));
        }
    }

    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut items: Vec<Value> = dirs.into_iter().map(|x| x.1).collect();
    items.extend(files.into_iter().map(|x| x.1));
    items.truncate(400);

    let parent_path = dir
        .parent()
        .map(|p| p.to_string_lossy().to_string());

    Ok(json!({
        "ok": true,
        "current_path": dir.to_string_lossy(),
        "parent_path": parent_path,
        "items": items
    }))
}

fn handle_agent_download(stream: &mut TcpStream, req: &ParsedHttpRequest, state: SharedState) {
    let (expected_token, server_ip, port, exe_opt, room_id, room_name) = {
        let st = state.lock().unwrap();
        let req_room = req
            .params
            .get("room")
            .cloned()
            .unwrap_or_else(|| st.db.rooms[0].id.clone());
        let room_obj = st
            .db
            .rooms
            .iter()
            .find(|r| r.id == req_room)
            .cloned()
            .unwrap_or_else(|| st.db.rooms[0].clone());
        (
            st.config.agent_token.clone(),
            st.server_ip.clone(),
            st.config.port,
            st.find_agent_exe(),
            room_obj.id,
            room_obj.name,
        )
    };

    let provided = req.params.get("k").map(|s| s.as_str()).unwrap_or("");
    if provided != expected_token {
        write_http_response(
            stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            "",
            b"403 Forbidden: Sai ma xac thuc Agent Token.",
        );
        return;
    }

    if req.path == "/agent-download/LabAgent.exe" {
        if let Some(exe_path) = exe_opt {
            if let Ok(bytes) = fs::read(exe_path) {
                write_http_response(
                    stream,
                    "200 OK",
                    "application/octet-stream",
                    "Content-Disposition: attachment; filename=\"LabAgent.exe\"\r\n",
                    &bytes,
                );
                return;
            }
        }
        write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "",
            b"Khong tim thay LabAgent.exe",
        );
        return;
    }

    if req.path == "/agent-download/config" {
        let cfg = AgentConfigFile {
            server_url: format!("ws://{}:{}/ws/agent", server_ip, port),
            token: expected_token,
            room_id,
            room_name,
            grid_interval_ms: 2000,
            focus_interval_ms: 120,
        };
        let body = serde_json::to_string_pretty(&cfg).unwrap_or_default();
        write_http_response(
            stream,
            "200 OK",
            "application/json; charset=utf-8",
            "",
            body.as_bytes(),
        );
        return;
    }

    if req.path == "/agent-download/install.ps1" {
        let base_url = format!("http://{}:{}/agent-download", server_ip, port);
        let body = format!(
            "$ErrorActionPreference = \"Stop\"\r\n\
$dir = Join-Path $env:LOCALAPPDATA \"LabAgentRust\"\r\n\
if (-not (Test-Path $dir)) {{ New-Item -ItemType Directory -Path $dir -Force | Out-Null }}\r\n\
Get-Process -Name \"LabAgent\" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue\r\n\
Start-Sleep -Milliseconds 400\r\n\
Write-Host \"[1/3] Dang tai LabAgent.exe (Rust) tu may chu {}:{}...\" -ForegroundColor Cyan\r\n\
Invoke-WebRequest -Uri \"{}/LabAgent.exe?k={}\" -OutFile (Join-Path $dir \"LabAgent.exe\") -UseBasicParsing\r\n\
Write-Host \"[2/3] Dang tai cau hinh phong may ({})...\" -ForegroundColor Cyan\r\n\
Invoke-WebRequest -Uri \"{}/config?k={}&room={}\" -OutFile (Join-Path $dir \"agent_config.json\") -UseBasicParsing\r\n\
Write-Host \"[3/3] Dang cai tu khoi dong User-level va chay Agent...\" -ForegroundColor Cyan\r\n\
$exe = Join-Path $dir \"LabAgent.exe\"\r\n\
Set-ItemProperty -Path \"HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\" -Name \"RustLabAgent\" -Value \"`\"$exe`\"\"\r\n\
Start-Process -FilePath $exe\r\n\
Write-Host \"[OK] HOAN TAT! May nhanh da ket noi ve May chu Hub ({}:{}).\" -ForegroundColor Green\r\n",
            server_ip, port, base_url, expected_token, room_id, base_url, expected_token, room_id, server_ip, port
        );
        write_http_response(
            stream,
            "200 OK",
            "text/plain; charset=utf-8",
            "",
            body.as_bytes(),
        );
        return;
    }

    write_http_response(stream, "404 Not Found", "text/plain", "", b"Not Found");
}

// ---------------- Mobile Android WebSocket (/ws/mobile) ----------------

fn handle_mobile_websocket(stream: TcpStream, state: SharedState) {
    let mut initial_machine = HOST_PC_ID.to_string();
    let mut is_admin = false;

    let callback = |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let uri = req.uri().to_string();
        let params = parse_query_params(&uri);
        let provided = params.get("token").map(|s| s.as_str()).unwrap_or("");
        if let Some(m) = params.get("machine") {
            if !m.trim().is_empty() {
                initial_machine = m.trim().to_string();
            }
        }
        let ident_opt = {
            let st = state.lock().unwrap();
            st.resolve_session_identity(provided)
        };
        if let Some(ident) = ident_opt {
            is_admin = ident.role == "admin";
            Ok(response)
        } else {
            let mut err = ErrorResponse::new(Some("Unauthorized Mobile Session".to_string()));
            *err.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
            Err(err)
        }
    };

    let mut ws = match tungstenite::accept_hdr(stream, callback) {
        Ok(ws) => ws,
        Err(_) => return,
    };

    let _ = ws
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(12)));

    let mut target_machine = initial_machine;
    if !is_admin && target_machine == HOST_PC_ID {
        let st = state.lock().unwrap();
        target_machine = st.db.machines.keys().next().cloned().unwrap_or_default();
    }
    if !target_machine.is_empty() && target_machine != HOST_PC_ID {
        let mut st = state.lock().unwrap();
        st.set_focused_machine(Some(target_machine.clone()));
    }

    let mut scale: f64 = 0.65;
    let mut quality: u8 = 60;
    let mut fps: u64 = 16;
    let mut paused = false;
    let mut in_flight: usize = 0;
    let mut last_frame_sent = Instant::now() - Duration::from_secs(10);
    let mut last_agent_rev: u64 = 0;
    let mut offline_notified = false;
    let mut prev_caret_focused = false;
    let mut last_caret_poll = Instant::now();

    loop {
        // 1. Drain inbound control JSON messages
        let mut disconnected = false;
        loop {
            match ws.read() {
                Ok(Message::Text(raw)) => {
                    if let Ok(msg) = serde_json::from_str::<Value>(&raw) {
                        let mtype = msg["type"].as_str().unwrap_or("");
                        if !is_admin
                            && (target_machine == HOST_PC_ID || target_machine.is_empty())
                            && matches!(
                                mtype,
                                "mouse_move_abs"
                                    | "mouse_move_rel"
                                    | "mouse_btn"
                                    | "mouse_scroll"
                                    | "key_replace"
                                    | "hotkey"
                            )
                        {
                            continue;
                        }
                        match mtype {
                            "ack" => {
                                in_flight = in_flight.saturating_sub(1);
                            }
                            "ping" => {
                                let pong = json!({ "type": "pong", "ts": msg["ts"] });
                                let _ = ws.send(Message::Text(pong.to_string()));
                            }
                            "switch_machine" => {
                                if let Some(mid) = msg["machine_id"].as_str() {
                                    if !is_admin && mid == HOST_PC_ID {
                                        let _ = ws.send(Message::Text(
                                            json!({
                                                "type": "status",
                                                "online": false,
                                                "message": "Tài khoản nội bộ chỉ được điều khiển các phòng máy khác, không được điều khiển Máy chủ Admin."
                                            })
                                            .to_string(),
                                        ));
                                        continue;
                                    }
                                    target_machine = mid.to_string();
                                    last_agent_rev = 0;
                                    in_flight = 0;
                                    offline_notified = false;
                                    let mut st = state.lock().unwrap();
                                    if target_machine == HOST_PC_ID {
                                        st.set_focused_machine(None);
                                    } else {
                                        st.set_focused_machine(Some(target_machine.clone()));
                                    }
                                }
                            }
                            "config" => {
                                if let Some(s) = msg["scale"].as_f64() {
                                    scale = s.clamp(0.25, 1.0);
                                }
                                if let Some(q) = msg["quality"].as_u64() {
                                    quality = q.clamp(20, 90) as u8;
                                }
                                if let Some(f) = msg["fps"].as_u64() {
                                    fps = f.clamp(1, 30);
                                }
                                if let Some(p) = msg["paused"].as_bool() {
                                    paused = p;
                                    if !paused {
                                        in_flight = 0;
                                    }
                                }
                            }
                            "mouse_move_abs" => {
                                let nx = msg["nx"].as_f64().unwrap_or(0.5);
                                let ny = msg["ny"].as_f64().unwrap_or(0.5);
                                if target_machine == HOST_PC_ID {
                                    handle_mouse_abs("move", nx, ny, 0, 0);
                                } else {
                                    let st = state.lock().unwrap();
                                    st.send_to_agent(
                                        &target_machine,
                                        ServerToAgentMsg::Mouse {
                                            action: "move".to_string(),
                                            x: nx,
                                            y: ny,
                                            button: 0,
                                            delta: 0,
                                        },
                                    );
                                }
                            }
                            "mouse_move_rel" => {
                                let dx = msg["dx"].as_f64().unwrap_or(0.0);
                                let dy = msg["dy"].as_f64().unwrap_or(0.0);
                                if target_machine == HOST_PC_ID {
                                    handle_mouse_rel(dx, dy);
                                } else {
                                    let st = state.lock().unwrap();
                                    st.send_to_agent(
                                        &target_machine,
                                        ServerToAgentMsg::MouseRel { dx, dy },
                                    );
                                }
                            }
                            "mouse_btn" => {
                                let btn_str = msg["button"].as_str().unwrap_or("left");
                                let act_str = msg["action"].as_str().unwrap_or("click");
                                let btn_num = match btn_str {
                                    "right" => 2,
                                    "middle" => 1,
                                    _ => 0,
                                };
                                let has_coords = msg["nx"].is_number() && msg["ny"].is_number();
                                if target_machine == HOST_PC_ID {
                                    if has_coords {
                                        handle_mouse_abs(
                                            act_str,
                                            msg["nx"].as_f64().unwrap_or(0.5),
                                            msg["ny"].as_f64().unwrap_or(0.5),
                                            btn_num,
                                            0,
                                        );
                                    } else {
                                        handle_mouse_button_here(btn_str, act_str);
                                    }
                                    if btn_num == 0 && matches!(act_str, "click" | "up" | "double") {
                                        thread::sleep(Duration::from_millis(55));
                                        if is_text_input_focused() {
                                            let _ = ws.send(Message::Text(
                                                json!({ "type": "input_focus", "focused": true })
                                                    .to_string(),
                                            ));
                                        }
                                    }
                                } else {
                                    let st = state.lock().unwrap();
                                    if has_coords {
                                        st.send_to_agent(
                                            &target_machine,
                                            ServerToAgentMsg::Mouse {
                                                action: act_str.to_string(),
                                                x: msg["nx"].as_f64().unwrap_or(0.5),
                                                y: msg["ny"].as_f64().unwrap_or(0.5),
                                                button: btn_num,
                                                delta: 0,
                                            },
                                        );
                                    } else {
                                        let (nx, ny) = (0.5, 0.5);
                                        // Send relative button without moving if agent supports it:
                                        // Map x < 0 as "keep current cursor position"
                                        let _ = (nx, ny);
                                        st.send_to_agent(
                                            &target_machine,
                                            ServerToAgentMsg::Mouse {
                                                action: format!("here_{}", act_str),
                                                x: -1.0,
                                                y: -1.0,
                                                button: btn_num,
                                                delta: 0,
                                            },
                                        );
                                    }
                                }
                            }
                            "mouse_scroll" => {
                                let dy = msg["dy"].as_i64().unwrap_or(0) as i32;
                                let dx = msg["dx"].as_i64().unwrap_or(0) as i32;
                                if target_machine == HOST_PC_ID {
                                    handle_mouse_scroll(dy, dx);
                                } else {
                                    let st = state.lock().unwrap();
                                    st.send_to_agent(
                                        &target_machine,
                                        ServerToAgentMsg::Mouse {
                                            action: "wheel_here".to_string(),
                                            x: -1.0,
                                            y: -1.0,
                                            button: 0,
                                            delta: dy,
                                        },
                                    );
                                }
                            }
                            "key_replace" => {
                                let bs = msg["backspaces"].as_u64().unwrap_or(0) as u32;
                                let text = msg["text"].as_str().unwrap_or("");
                                if target_machine == HOST_PC_ID {
                                    send_replace_text(bs, text);
                                } else {
                                    let st = state.lock().unwrap();
                                    st.send_to_agent(
                                        &target_machine,
                                        ServerToAgentMsg::KeyReplace {
                                            backspaces: bs,
                                            text: text.to_string(),
                                        },
                                    );
                                }
                            }
                            "key_text" => {
                                let text = msg["text"].as_str().unwrap_or("");
                                if target_machine == HOST_PC_ID {
                                    send_replace_text(0, text);
                                } else {
                                    let st = state.lock().unwrap();
                                    st.send_to_agent(
                                        &target_machine,
                                        ServerToAgentMsg::KeyReplace {
                                            backspaces: 0,
                                            text: text.to_string(),
                                        },
                                    );
                                }
                            }
                            "key_hotkey" => {
                                let keys: Vec<String> = msg["keys"]
                                    .as_array()
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                if !keys.is_empty() {
                                    if target_machine == HOST_PC_ID {
                                        let _ = send_hotkey(&keys);
                                    } else {
                                        let st = state.lock().unwrap();
                                        st.send_to_agent(
                                            &target_machine,
                                            ServerToAgentMsg::Hotkey { keys },
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Message::Ping(p)) => {
                    let _ = ws.send(Message::Pong(p));
                }
                Ok(Message::Close(_)) => {
                    disconnected = true;
                    break;
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(ref e))
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(_) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            break;
        }

        // 2. Periodic text-input focus check -> auto-open mobile keyboard
        if !paused && last_caret_poll.elapsed() >= Duration::from_millis(260) {
            last_caret_poll = Instant::now();
            let now_focused = if target_machine.is_empty() || (!is_admin && target_machine == HOST_PC_ID) {
                false
            } else if target_machine == HOST_PC_ID {
                has_active_caret()
            } else {
                let st = state.lock().unwrap();
                st.live_agents
                    .get(&target_machine)
                    .map(|a| a.input_focused)
                    .unwrap_or(false)
            };
            if now_focused && !prev_caret_focused {
                let _ = ws.send(Message::Text(
                    json!({ "type": "input_focus", "focused": true }).to_string(),
                ));
            }
            prev_caret_focused = now_focused;
        }

        // 3. Outbound Binary Frame Streaming
        let interval = Duration::from_millis((1000 / fps.max(1)).max(33));
        if !paused && in_flight < 2 && last_frame_sent.elapsed() >= interval {
            if target_machine.is_empty() || (!is_admin && target_machine == HOST_PC_ID) {
                if !offline_notified {
                    let msg = if is_admin {
                        "Chưa có máy nào được chọn."
                    } else {
                        "Tài khoản nội bộ chỉ được điều khiển các phòng máy khác (không điều khiển Máy chủ Admin)."
                    };
                    let _ = ws.send(Message::Text(
                        json!({
                            "type": "status",
                            "online": false,
                            "message": msg
                        })
                        .to_string(),
                    ));
                    offline_notified = true;
                }
            } else if target_machine == HOST_PC_ID {
                let sw = { state.lock().unwrap().host_screen_w.max(1280) };
                let max_w = ((sw as f64) * scale).round().max(360.0) as u32;
                if let Some(frame) = capture_screen_jpeg(max_w, quality) {
                    let packet = pack_s25f_binary_frame(
                        frame.screen_w,
                        frame.screen_h,
                        frame.cur_x,
                        frame.cur_y,
                        frame.img_w,
                        frame.img_h,
                        &frame.jpeg_bytes,
                    );
                    if ws.send(Message::Binary(packet)).is_err() {
                        break;
                    }
                    in_flight += 1;
                    last_frame_sent = Instant::now();
                }
            } else {
                let maybe_packet = {
                    let st = state.lock().unwrap();
                    if let Some(agent) = st.live_agents.get(&target_machine) {
                        if !agent.online {
                            Err("Máy nhánh hiện đang ngoại tuyến hoặc đã tắt nguồn.")
                        } else if let Some(ref frame) = agent.latest_frame {
                            if frame.revision != last_agent_rev {
                                last_agent_rev = frame.revision;
                                Ok(Some(pack_s25f_binary_frame(
                                    frame.screen_w,
                                    frame.screen_h,
                                    frame.cur_x,
                                    frame.cur_y,
                                    frame.width as u32,
                                    frame.height as u32,
                                    &frame.raw_jpeg,
                                )))
                            } else {
                                Ok(None)
                            }
                        } else {
                            Ok(None)
                        }
                    } else {
                        Err("Máy nhánh chưa kết nối về máy chủ.")
                    }
                };

                match maybe_packet {
                    Ok(Some(pkt)) => {
                        if offline_notified {
                            offline_notified = false;
                            let _ = ws.send(Message::Text(
                                json!({ "type": "screen_status", "locked": false }).to_string(),
                            ));
                        }
                        if ws.send(Message::Binary(pkt)).is_err() {
                            break;
                        }
                        in_flight += 1;
                        last_frame_sent = Instant::now();
                    }
                    Ok(None) => {}
                    Err(msg) => {
                        if !offline_notified {
                            offline_notified = true;
                            let _ = ws.send(Message::Text(
                                json!({
                                    "type": "screen_status",
                                    "locked": true,
                                    "message": msg
                                })
                                .to_string(),
                            ));
                        }
                        last_frame_sent = Instant::now();
                    }
                }
            }
        }
    }

    if target_machine != HOST_PC_ID {
        let mut st = state.lock().unwrap();
        if st.focused_machine.as_deref() == Some(target_machine.as_str()) {
            st.set_focused_machine(None);
        }
    }
}

// ---------------- Branch Agent WebSocket (/ws/agent) ----------------

fn handle_agent_websocket(stream: TcpStream, state: SharedState) {
    let remote_ip = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let expected_token = {
        let st = state.lock().unwrap();
        st.config.agent_token.clone()
    };

    let callback = |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let uri = req.uri().to_string();
        let params = parse_query_params(&uri);
        let provided = params.get("token").map(|s| s.as_str()).unwrap_or("");
        if uri.starts_with("/ws/agent") && provided == expected_token {
            Ok(response)
        } else {
            let mut err = ErrorResponse::new(Some("Unauthorized Agent Token".to_string()));
            *err.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
            Err(err)
        }
    };

    let mut ws = match tungstenite::accept_hdr(stream, callback) {
        Ok(ws) => ws,
        Err(_) => return,
    };

    let _ = ws
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(80)));

    let (tx, rx) = mpsc::channel::<ServerToAgentMsg>();
    let mut machine_id: Option<String> = None;

    loop {
        while let Ok(cmd) = rx.try_recv() {
            if let Ok(txt) = serde_json::to_string(&cmd) {
                if ws.send(Message::Text(txt)).is_err() {
                    break;
                }
            }
        }

        match ws.read() {
            Ok(Message::Text(text)) => {
                if let Ok(parsed) = serde_json::from_str::<AgentToServerMsg>(&text) {
                    match parsed {
                        AgentToServerMsg::Register {
                            machine_id: mid,
                            hostname,
                            ip,
                            mac,
                            os_user,
                            room_id,
                            screen_w,
                            screen_h,
                            locked,
                            frozen,
                            cpu,
                            ram_pct,
                            active_window,
                        } => {
                            let id = if !mid.trim().is_empty() {
                                mid.trim().to_string()
                            } else {
                                remote_ip.clone()
                            };
                            machine_id = Some(id.clone());

                            let mut st = state.lock().unwrap();
                            let valid_room = if st.db.rooms.iter().any(|r| r.id == room_id) {
                                room_id
                            } else if let Some(existing) = st.db.machines.get(&id) {
                                existing.room_id.clone()
                            } else {
                                st.db.rooms[0].id.clone()
                            };

                            let display_name = st
                                .db
                                .machines
                                .get(&id)
                                .map(|m| m.name.clone())
                                .filter(|n| !n.is_empty())
                                .unwrap_or_else(|| hostname.clone());

                            let final_ip = if ip.is_empty() { remote_ip.clone() } else { ip };
                            let final_mac = if mac.is_empty() {
                                st.db
                                    .machines
                                    .get(&id)
                                    .map(|m| m.mac.clone())
                                    .unwrap_or_default()
                            } else {
                                mac
                            };

                            let existing_note = st
                                .db
                                .machines
                                .get(&id)
                                .map(|m| m.note.clone())
                                .unwrap_or_default();

                            let existing_seat = st
                                .db
                                .machines
                                .get(&id)
                                .map(|m| m.seat)
                                .unwrap_or(0);
                            let assigned_seat = if existing_seat > 0 {
                                existing_seat
                            } else {
                                st.next_free_seat(&valid_room)
                            };

                            st.db.machines.insert(
                                id.clone(),
                                MachineRecord {
                                    id: id.clone(),
                                    name: display_name.clone(),
                                    ip: final_ip.clone(),
                                    mac: final_mac.clone(),
                                    room_id: valid_room,
                                    os_user: os_user.clone(),
                                    note: existing_note,
                                    last_seen: Some(Local::now().format("%H:%M:%S %d/%m").to_string()),
                                    seat: assigned_seat,
                                },
                            );

                            let desired_mode = if st.focused_machine.as_deref() == Some(id.as_str()) {
                                "focus"
                            } else {
                                "grid"
                            };
                            if desired_mode == "focus" {
                                let _ = tx.send(ServerToAgentMsg::SetStreamMode {
                                    mode: "focus".to_string(),
                                });
                            }

                            st.live_agents.insert(
                                id.clone(),
                                LiveAgentState {
                                    tx: tx.clone(),
                                    online: true,
                                    locked,
                                    frozen,
                                    input_focused: false,
                                    cpu,
                                    ram_pct,
                                    active_window,
                                    screen_w,
                                    screen_h,
                                    os_user: os_user.clone(),
                                    hostname,
                                    ip: final_ip.clone(),
                                    mac: final_mac,
                                    stream_mode: desired_mode.to_string(),
                                    latest_frame: None,
                                    processes: Vec::new(),
                                },
                            );
                            st.add_audit(
                                "KẾT NỐI",
                                &display_name,
                                &format!("IP: {} | User: {}", final_ip, os_user),
                            );
                        }
                        AgentToServerMsg::Telemetry {
                            cpu,
                            ram_pct,
                            active_window,
                            locked,
                            frozen,
                            input_focused,
                            screen_w,
                            screen_h,
                        } => {
                            if let Some(ref id) = machine_id {
                                let mut st = state.lock().unwrap();
                                if let Some(agent) = st.live_agents.get_mut(id) {
                                    agent.cpu = cpu;
                                    agent.ram_pct = ram_pct;
                                    agent.active_window = active_window;
                                    agent.locked = locked;
                                    agent.frozen = frozen;
                                    agent.input_focused = input_focused;
                                    if screen_w > 0 {
                                        agent.screen_w = screen_w;
                                    }
                                    if screen_h > 0 {
                                        agent.screen_h = screen_h;
                                    }
                                }
                            }
                        }
                        AgentToServerMsg::Frame {
                            w,
                            h,
                            cur_x,
                            cur_y,
                            data,
                            ..
                        } => {
                            if let Some(ref id) = machine_id {
                                if let Ok(raw_jpeg) =
                                    base64::engine::general_purpose::STANDARD.decode(&data)
                                {
                                    if let Some((iw, ih, rgba)) = decode_jpeg_to_rgba(&raw_jpeg) {
                                        let mut st = state.lock().unwrap();
                                        st.frame_counter += 1;
                                        let rev = st.frame_counter;
                                        if let Some(agent) = st.live_agents.get_mut(id) {
                                            agent.latest_frame = Some(LiveFrame {
                                                revision: rev,
                                                width: iw,
                                                height: ih,
                                                screen_w: if w > 0 { w } else { agent.screen_w },
                                                screen_h: if h > 0 { h } else { agent.screen_h },
                                                cur_x,
                                                cur_y,
                                                rgba,
                                                raw_jpeg,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                        AgentToServerMsg::Processes { processes } => {
                            if let Some(ref id) = machine_id {
                                let mut st = state.lock().unwrap();
                                if let Some(agent) = st.live_agents.get_mut(id) {
                                    agent.processes = processes;
                                }
                            }
                        }
                        AgentToServerMsg::TransferStatus {
                            file_name,
                            ok,
                            message,
                            saved_path,
                            ..
                        } => {
                            if let Some(ref id) = machine_id {
                                let mut st = state.lock().unwrap();
                                let mname = st
                                    .db
                                    .machines
                                    .get(id)
                                    .map(|m| m.name.clone())
                                    .unwrap_or_else(|| id.clone());
                                let status_txt = if ok {
                                    format!("[{}] {}: {} ({})", mname, file_name, message, saved_path)
                                } else {
                                    format!("[{}] Lỗi {}: {}", mname, file_name, message)
                                };
                                st.transfer_status_msg = Some(status_txt.clone());
                                st.add_audit("CHUYỂN TỆP / CÀI ĐẶT", &mname, &status_txt);
                            }
                        }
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
    }

    if let Some(id) = machine_id {
        let mut st = state.lock().unwrap();
        if let Some(agent) = st.live_agents.get_mut(&id) {
            agent.online = false;
        }
        let name = st
            .db
            .machines
            .get(&id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.clone());
        st.add_audit("NGẮT KẾT NỐI", &name, "Máy nhánh đã ngắt kết nối Agent");
    }
}
