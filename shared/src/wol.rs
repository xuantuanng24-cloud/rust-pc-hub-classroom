use crate::detect_lan_ip;
use std::collections::HashSet;
use std::net::UdpSocket;

/// Send IEEE 802 Wake-on-LAN Magic Packet across UDP ports 9 and 7.
pub fn send_wake_on_lan(mac_address: &str, broadcast_ip: &str) -> Result<String, String> {
    let hex_clean: String = mac_address
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();

    if hex_clean.len() != 12 {
        return Err(
            "Địa chỉ MAC không hợp lệ (cần đủ 12 ký tự Hex, ví dụ AA:BB:CC:DD:EE:FF).".to_string(),
        );
    }

    let mut mac_bytes = [0u8; 6];
    for i in 0..6 {
        let byte_str = &hex_clean[i * 2..i * 2 + 2];
        mac_bytes[i] = u8::from_str_radix(byte_str, 16)
            .map_err(|_| "Không thể giải mã địa chỉ MAC.".to_string())?;
    }

    let mut magic_packet = [0u8; 102];
    for b in &mut magic_packet[0..6] {
        *b = 0xFF;
    }
    for chunk in magic_packet[6..].chunks_exact_mut(6) {
        chunk.copy_from_slice(&mac_bytes);
    }

    let mut targets: HashSet<String> = HashSet::new();
    targets.insert("255.255.255.255".to_string());
    if !broadcast_ip.trim().is_empty() {
        targets.insert(broadcast_ip.trim().to_string());
    }

    let lan_ip = detect_lan_ip();
    let octets: Vec<&str> = lan_ip.split('.').collect();
    if octets.len() == 4 {
        targets.insert(format!("{}.{}.{}.255", octets[0], octets[1], octets[2]));
    }

    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Lỗi mở UDP socket: {}", e))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("Không thể bật UDP Broadcast: {}", e))?;

    let mut sent = 0usize;
    for addr in &targets {
        for port in [9u16, 7u16] {
            if sock.send_to(&magic_packet, format!("{}:{}", addr, port)).is_ok() {
                sent += 1;
            }
        }
    }

    if sent == 0 {
        return Err("Không thể gửi gói tin Wake-on-LAN qua card mạng hiện tại.".to_string());
    }

    let formatted = format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac_bytes[0], mac_bytes[1], mac_bytes[2], mac_bytes[3], mac_bytes[4], mac_bytes[5]
    );
    Ok(format!("Đã phát tín hiệu bật nguồn Wake-on-LAN tới MAC {}!", formatted))
}
