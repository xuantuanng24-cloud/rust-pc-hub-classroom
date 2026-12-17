use crate::state::SharedState;
use image::{ImageFormat, RgbaImage};
use qrcode::{Color, QrCode};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;

const CREATE_NO_WINDOW: u32 = 0x08000000;

static TUNNEL_CHILD: Mutex<Option<Child>> = Mutex::new(None);

/// Render a QR code into an RGBA buffer + save PNG to `QR_Ket_Noi_S25_Ultra.png`.
pub fn generate_qr_assets(url: &str, out_png: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let code = QrCode::new(url.as_bytes()).ok()?;
    let mod_w = code.width();
    let colors = code.into_colors();
    let border = 3usize;
    let scale = 8usize;
    let total_mods = mod_w + border * 2;
    let img_dim = total_mods * scale;
    let mut rgba = vec![255u8; img_dim * img_dim * 4];

    for my in 0..mod_w {
        for mx in 0..mod_w {
            let is_dark = colors[my * mod_w + mx] == Color::Dark;
            if !is_dark {
                continue;
            }
            let px0 = (mx + border) * scale;
            let py0 = (my + border) * scale;
            for dy in 0..scale {
                for dx in 0..scale {
                    let idx = ((py0 + dy) * img_dim + (px0 + dx)) * 4;
                    rgba[idx] = 10;
                    rgba[idx + 1] = 15;
                    rgba[idx + 2] = 30;
                    rgba[idx + 3] = 255;
                }
            }
        }
    }

    if let Some(img) = RgbaImage::from_raw(img_dim as u32, img_dim as u32, rgba.clone()) {
        let mut fh = fs::File::create(out_png).ok();
        if let Some(ref mut f) = fh {
            let _ = img.write_to(f, ImageFormat::Png);
        }
    }

    Some((img_dim, img_dim, rgba))
}

pub fn update_qr_and_tunnel_info(state: &SharedState, url: &str, is_tunnel: bool) {
    let (base_dir, lan_url, mobile_pin, pc_name, host_mac) = {
        let st = state.lock().unwrap();
        (
            st.base_dir.clone(),
            format!("http://{}:{}", st.server_ip, st.config.port),
            st.config.mobile_pin.clone(),
            st.host_name.clone(),
            st.host_mac.clone(),
        )
    };

    let png_path = base_dir.join("QR_Ket_Noi_S25_Ultra.png");
    let qr_rgba = generate_qr_assets(url, &png_path);

    let info_json = serde_json::json!({
        "lan_url": lan_url,
        "tunnel_url": if is_tunnel { Some(url) } else { None },
        "active_url": url,
        "mobile_pin": mobile_pin,
        "pc_name": pc_name,
        "mac": host_mac,
    });
    let info_path = base_dir.join("data").join("tunnel_info.json");
    let _ = fs::write(
        info_path,
        serde_json::to_string_pretty(&info_json).unwrap_or_default(),
    );

    let mut st = state.lock().unwrap();
    if is_tunnel {
        st.tunnel_url = Some(url.to_string());
        st.tunnel_status = format!("Đang mở kết nối 4G/5G: {}", url);
    }
    if qr_rgba.is_some() {
        st.qr_rgba = qr_rgba;
        st.qr_revision += 1;
    }
}

fn find_cloudflared(base_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        base_dir.join("tools").join("cloudflared.exe"),
        base_dir.join("cloudflared.exe"),
        PathBuf::from(r"C:\Users\Hactech\.gemini\antigravity\scratch\rust-lab-remote\dist\tools\cloudflared.exe"),
        PathBuf::from(r"C:\Users\Hactech\.gemini\antigravity\scratch\s25-pc-remote\tools\cloudflared.exe"),
    ];
    for c in candidates {
        if c.exists() {
            return Some(c);
        }
    }
    None
}

pub fn start_tunnel(state: SharedState) {
    stop_tunnel();

    let (base_dir, port) = {
        let mut st = state.lock().unwrap();
        st.tunnel_status = "Đang khởi tạo đường truyền HTTPS 4G/5G (Cloudflare)...".to_string();
        (st.base_dir.clone(), st.config.port)
    };

    let Some(exe) = find_cloudflared(&base_dir) else {
        let mut st = state.lock().unwrap();
        st.tunnel_status = "Không tìm thấy tools\\cloudflared.exe — chỉ dùng mạng nội bộ LAN/Tailscale.".to_string();
        return;
    };

    let spawn_res = Command::new(&exe)
        .args([
            "tunnel",
            "--url",
            &format!("http://127.0.0.1:{}", port),
            "--no-autoupdate",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    let mut child = match spawn_res {
        Ok(c) => c,
        Err(e) => {
            let mut st = state.lock().unwrap();
            st.tunnel_status = format!("Lỗi mở Cloudflare Tunnel: {}", e);
            return;
        }
    };

    let stderr = child.stderr.take();
    let stdout = child.stdout.take();
    if let Ok(mut guard) = TUNNEL_CHILD.lock() {
        *guard = Some(child);
    }

    let watch_stream = move |reader: Box<dyn std::io::Read + Send>, st_ref: SharedState| {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            if let Some(pos) = line.find("https://") {
                let tail = &line[pos..];
                let url_end = tail
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '|' || c == ')')
                    .unwrap_or(tail.len());
                let candidate = &tail[..url_end];
                if candidate.contains(".trycloudflare.com") {
                    update_qr_and_tunnel_info(&st_ref, candidate, true);
                    let mut st = st_ref.lock().unwrap();
                    st.add_audit("ANDROID 4G/5G", "Cloudflare Tunnel", candidate);
                }
            }
        }
    };

    if let Some(err_stream) = stderr {
        let s1 = state.clone();
        thread::spawn(move || watch_stream(Box::new(err_stream), s1));
    }
    if let Some(out_stream) = stdout {
        let s2 = state.clone();
        thread::spawn(move || watch_stream(Box::new(out_stream), s2));
    }
}

pub fn stop_tunnel() {
    if let Ok(mut guard) = TUNNEL_CHILD.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
