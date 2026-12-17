use crate::state::{ScannedHost, SharedState};
use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn start_lan_scan(state: SharedState, subnet_prefix: String) {
    let clean = subnet_prefix.trim().trim_end_matches('.').to_string();
    {
        let mut st = state.lock().unwrap();
        if st.scan_in_progress {
            return;
        }
        st.scan_in_progress = true;
        st.scan_results.clear();
        st.scan_status = format!("Đang quét song song {}.1 – {}.254 ...", clean, clean);
    }

    thread::spawn(move || {
        let parts: Vec<&str> = clean.split('.').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.parse::<u8>().is_err()) {
            let mut st = state.lock().unwrap();
            st.scan_in_progress = false;
            st.scan_status = "Dải mạng không hợp lệ (hãy nhập dạng: 10.0.0 hoặc 192.168.1)".to_string();
            return;
        }

        let found: Arc<Mutex<Vec<ScannedHost>>> = Arc::new(Mutex::new(Vec::new()));
        let queue: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new((1u8..=254u8).collect()));
        let ports_to_check: [u16; 8] = [445, 135, 3389, 22, 80, 443, 8006, 8080];

        let mut handles = Vec::new();
        for _ in 0..48 {
            let q = queue.clone();
            let f = found.clone();
            let sub = clean.clone();
            handles.push(thread::spawn(move || loop {
                let octet = {
                    let mut g = q.lock().unwrap();
                    g.pop()
                };
                let Some(o) = octet else { break };
                let ip = format!("{}.{}", sub, o);

                let ping_ok = Command::new("ping")
                    .args(["-n", "1", "-w", "220", &ip])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .map(|out| out.status.success())
                    .unwrap_or(false);

                if !ping_ok {
                    continue;
                }

                let mut open_ports = Vec::new();
                for &pt in &ports_to_check {
                    if let Ok(addr) = format!("{}:{}", ip, pt).parse::<SocketAddr>() {
                        if TcpStream::connect_timeout(&addr, Duration::from_millis(180)).is_ok() {
                            open_ports.push(pt);
                        }
                    }
                }

                let is_win = open_ports.contains(&445)
                    || open_ports.contains(&135)
                    || open_ports.contains(&3389);

                f.lock().unwrap().push(ScannedHost {
                    ip,
                    name: format!("PC-{}", o),
                    mac: String::new(),
                    ports: open_ports,
                    is_windows_likely: is_win,
                });
            }));
        }

        for h in handles {
            let _ = h.join();
        }

        let mut arp_map: HashMap<String, String> = HashMap::new();
        if let Ok(out) = Command::new("arp")
            .arg("-a")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 2 && cols[0].starts_with(&clean) && cols[1].contains('-') {
                    arp_map.insert(cols[0].to_string(), cols[1].replace('-', ":").to_uppercase());
                }
            }
        }

        let mut results = found.lock().unwrap().clone();
        for item in &mut results {
            if let Some(mac) = arp_map.get(&item.ip) {
                item.mac = mac.clone();
            }
        }
        results.sort_by_key(|h| {
            h.ip.split('.')
                .last()
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0)
        });

        let count = results.len();
        let mut st = state.lock().unwrap();
        st.scan_results = results;
        st.scan_in_progress = false;
        st.scan_status = format!("Hoàn tất: phát hiện {} thiết bị đang bật trên {}.0/24", count, clean);
        st.add_audit("DÒ MẠNG LAN", &format!("{}.0/24", clean), &format!("Phát hiện {} thiết bị", count));
    });
}
