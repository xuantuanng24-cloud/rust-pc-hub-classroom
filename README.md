# Rust PC Hub — Quản lý Phòng Máy & Điều khiển từ xa trên Windows 10 + Samsung S25 Ultra

Phần mềm hợp nhất viết hoàn toàn bằng **Rust** (`eframe`/`egui` + `tungstenite` + Win32 API), lấy **máy PC Windows 10 của bạn làm Máy chủ Trung tâm (`LabRemoteServer.exe`)** để vừa quản lý toàn bộ phòng máy trên màn hình máy tính, vừa điều khiển toàn bộ máy chủ và các máy con từ xa trên **điện thoại Android Samsung S25 Ultra**.

## 1. Hai tệp thực thi thuần Rust (`dist\`)
- **`dist\LabRemoteServer.exe`**: Chạy trên máy chủ PC Windows 10 của bạn.
  - Giao diện đồ họa Tiếng Việt 60 FPS: Giám sát lưới phòng máy, khóa/mở màn hình, gửi thông báo, dò mạng LAN, nhật ký can thiệp, bảo mật.
  - Tích hợp sẵn **WebSocket & Web App PWA Android** cổng `8080` + **Cloudflare HTTPS Tunnel 4G/5G** + **Mã QR kết nối ngay** trong tab `📱 Điện thoại S25 Ultra`.
  - Hỗ trợ chế độ chạy ngầm `--headless --tunnel` (không cần mở cửa sổ giao diện).
- **`dist\LabAgent.exe`**: Chạy ngầm không cửa sổ trên các máy nhánh Windows 10/11 (không cần quyền Admin).

## 2. Cách sử dụng nhanh
1. Nháy đúp **[1_MO_PHAN_MEM_WIN10_VA_ANDROID.bat](1_MO_PHAN_MEM_WIN10_VA_ANDROID.bat)** trên máy chủ Windows 10.
   - Đăng nhập giao diện Windows 10 bằng: `admin` / `admin@2026`.
   - Mở tab **`📱 Điện thoại S25 Ultra (QR)`** để lấy **Mã QR** & **Link 4G/5G HTTPS** & **Mã PIN Android** (mặc định `SM84-U44Q`).
2. Trên **Samsung S25 Ultra**:
   - Quét mã QR bằng Camera $\rightarrow$ Mở bằng Chrome $\rightarrow$ Nhập Mã PIN `SM84-U44Q` $\rightarrow$ Bấm **`📲 Cài App`** ở góc trên để cài ra màn hình chính Android.
3. Trên giao diện điện thoại S25 Ultra:
   - **Tab `💻 Chuột & Màn`**: Dùng **Bàn di chuột Laptop** (nửa trên xem màn hình rõ nét, nửa dưới rê 1 ngón, cuộn 1 ngón ở mép phải `CUỘN`, bấm giữ `Chuột Trái` bằng ngón cái trái + kéo bằng ngón phải) + nút **`⌨️ Bàn phím`** gõ Tiếng Việt trực tiếp từng chữ như bàn phím điện thoại.
   - **Tab `🏫 Phòng Máy`**: Xem trực tiếp tất cả các máy trong từng phòng, chạm vào bất kỳ máy nào để điều khiển, khóa/mở khóa, gửi thông báo, **Bật máy từ xa (Wake-on-LAN)** hoặc **Tắt máy cả phòng**.
   - **Tab `📁 Tệp tin`**: Tải tài liệu từ máy chủ về điện thoại hoặc gửi ảnh/tệp từ điện thoại lên máy chủ.

## 3. Triển khai sang các máy nhánh trong phòng
Vào tab **`📦 Triển khai máy nhánh`** trên Windows 10 $\rightarrow$ chọn phòng $\rightarrow$ sao chép **1 dòng lệnh PowerShell** dán vào `Win + R` trên các máy con (hoặc đóng gói `client_package` chép qua USB).
