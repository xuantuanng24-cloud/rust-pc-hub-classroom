# Ghi chú lưu trạng thái — Rust PC Hub (Phòng Máy & S25 Ultra)

Cập nhật lần cuối: 17/12/2026

## 1. Vị trí dự án
- Thư mục mã nguồn & bản chạy: `C:\Users\Hactech\.gemini\antigravity\scratch\rust-lab-remote`
- Hai file thực thi đã biên dịch Release sẵn trong `dist\`:
  - `dist\LabRemoteServer.exe` (Máy chủ Hub trên Windows 10 — giao diện 60 FPS + nhúng sẵn PWA cho Android S25 Ultra)
  - `dist\LabAgent.exe` (Agent chạy ngầm trên các máy nhánh/sinh viên)

## 2. Những tính năng đã hoàn thành & kiểm thử PASS
- **Giao diện Windows 10 & S25 Ultra (Android PWA)**:
  - Sơ đồ lớp học **1 Máy Giáo Viên (`HOST-PC`) + 40 Máy Sinh Viên (`M01`–`M40`)** với Live View màn hình từng máy.
  - **Thêm máy mới vào từng phòng** (Tên máy, IP, MAC, vị trí chỗ ngồi `1..40`).
  - **Can thiệp trực tiếp từng máy hoặc cả phòng**:
    - Đóng/mở máy (`⚡ Wake-on-LAN`, `⏻ Tắt máy`, `🔄 Khởi động lại`, `🌙 Sleep`).
    - Khóa/Mở khóa màn hình, gửi thông báo, mở trang web/ứng dụng, đóng ứng dụng đang chạy.
    - **Chuyển dữ liệu** từ máy Admin hoặc S25 Ultra xuống từng máy / cả phòng.
    - **Cài đặt phần mềm từ xa**: đẩy file `.exe`/`.msi`/`.bat`/`.ps1` tự chạy cài đặt hoặc cài qua **Winget** (`Google.Chrome`, `7zip.7zip`, `VideoLAN.VLC`...).
  - **Điều khiển trên S25 Ultra**: Bàn di chuột Laptop tách màn hình + dải cuộn mép phải + nút Chuột Trái/Phải cứng + Bàn phím điện thoại gõ Tiếng Việt trực tiếp + S Pen.

## 3. Thông tin đăng nhập mặc định
- **Windows 10 GUI (`LabRemoteServer.exe`)**: `admin` / `admin@2026`
- **Điện thoại Samsung S25 Ultra (PWA)**: Mã PIN `SM84-U44Q` (có thể đổi trong Cài đặt bảo mật)

## 4. Cách mở lại nhanh vào ngày mai
1. Nháy đúp `1_MO_PHAN_MEM_WIN10_VA_ANDROID.bat` để mở giao diện quản lý phòng máy + tự tạo link HTTPS 4G/5G & mã QR cho S25 Ultra.
2. Triển khai `dist\LabAgent.exe` sang các máy sinh viên bằng **1 dòng lệnh LAN** trong tab **`📦 Triển khai máy nhánh`**.
3. Nếu sửa mã nguồn Rust, chạy `BUILD_RELEASE.bat` để biên dịch lại `dist\LabRemoteServer.exe` và `dist\LabAgent.exe`.
