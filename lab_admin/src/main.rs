#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod scanner;
mod server;
mod state;
mod tunnel;

use eframe::egui;
use egui::{
    Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, Pos2, Rect, RichText,
    Stroke, TextureHandle, TextureOptions, Vec2,
};
use lab_shared::{MachineRecord, Room, ServerToAgentMsg};
use state::{random_hex, start_host_telemetry_thread, AppState, SharedState};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone, Copy)]
enum ActiveTab {
    Dashboard,
    Mobile,
    Scanner,
    Deploy,
    Audit,
    AccountsNotes,
    Security,
}

#[derive(PartialEq, Clone, Copy)]
enum StatusFilter {
    All,
    Online,
    Offline,
}

#[derive(PartialEq, Clone, Copy)]
enum DashboardViewMode {
    Classroom40,
    Cards,
}

struct AlertDialog {
    target_id: Option<String>,
    is_lock_dialog: bool,
    title: String,
    message: String,
}

struct LabAdminApp {
    state: SharedState,
    logged_in: bool,
    login_user: String,
    login_pass: String,
    login_err: String,

    active_tab: ActiveTab,
    selected_room: String,
    view_mode: DashboardViewMode,
    status_filter: StatusFilter,
    search_query: String,
    card_width: f32,

    textures: HashMap<String, (u64, TextureHandle)>,
    host_texture: Option<(u64, TextureHandle)>,
    qr_texture: Option<(u64, TextureHandle)>,

    control_machine_id: Option<String>,
    remote_control_enabled: bool,
    show_side_drawer: bool,
    remote_url_input: String,
    last_mouse_move: Instant,

    // Push file / Install software inputs
    push_file_path: String,
    push_dest_dir: String,
    push_run_after: bool,
    push_run_args: String,
    winget_pkg_input: String,

    // Add Machine modal
    show_add_machine: bool,
    add_m_room_id: String,
    add_m_name: String,
    add_m_ip: String,
    add_m_mac: String,
    add_m_seat_str: String,
    add_m_note: String,

    // Room Push modal
    show_room_push: bool,

    show_add_room: bool,
    new_room_name: String,
    new_room_subnet: String,
    new_room_desc: String,

    alert_dialog: Option<AlertDialog>,

    scan_subnet_input: String,

    deploy_room_id: String,
    deploy_status: String,

    cur_pass_input: String,
    new_pass_input: String,
    cur_pin_input: String,
    new_pin_input: String,
    pass_status: String,

    selected_account_filter: String,
    note_machine_id: String,
    note_info_input: String,
    note_status_input: String,
    note_date_input: String,
    note_parts_input: String,

    toast_msg: Option<(String, Instant, bool)>,
}

impl LabAdminApp {
    fn new(cc: &eframe::CreationContext<'_>, state: SharedState) -> Self {
        setup_vietnamese_fonts(&cc.egui_ctx);
        configure_dark_theme(&cc.egui_ctx);

        let default_room = {
            let st = state.lock().unwrap();
            st.db
                .rooms
                .first()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| "room-01".to_string())
        };

        Self {
            state,
            logged_in: false,
            login_user: "admin".to_string(),
            login_pass: String::new(),
            login_err: String::new(),

            active_tab: ActiveTab::Dashboard,
            selected_room: "all".to_string(),
            view_mode: DashboardViewMode::Classroom40,
            status_filter: StatusFilter::All,
            search_query: String::new(),
            card_width: 310.0,

            textures: HashMap::new(),
            host_texture: None,
            qr_texture: None,

            control_machine_id: None,
            remote_control_enabled: false,
            show_side_drawer: true,
            remote_url_input: String::new(),
            last_mouse_move: Instant::now(),

            push_file_path: String::new(),
            push_dest_dir: "%USERPROFILE%\\Desktop\\Tai_Lieu_Tu_Giao_Vien".to_string(),
            push_run_after: false,
            push_run_args: String::new(),
            winget_pkg_input: String::new(),

            show_add_machine: false,
            add_m_room_id: default_room.clone(),
            add_m_name: String::new(),
            add_m_ip: String::new(),
            add_m_mac: String::new(),
            add_m_seat_str: String::new(),
            add_m_note: String::new(),

            show_room_push: false,

            show_add_room: false,
            new_room_name: String::new(),
            new_room_subnet: "10.0.0.0/24".to_string(),
            new_room_desc: String::new(),

            alert_dialog: None,

            scan_subnet_input: "10.0.0".to_string(),

            deploy_room_id: default_room,
            deploy_status: String::new(),

            cur_pass_input: String::new(),
            new_pass_input: String::new(),
            cur_pin_input: String::new(),
            new_pin_input: String::new(),
            pass_status: String::new(),

            selected_account_filter: String::new(),
            note_machine_id: state::HOST_PC_ID.to_string(),
            note_info_input: String::new(),
            note_status_input: "Bình thường".to_string(),
            note_date_input: String::new(),
            note_parts_input: String::new(),

            toast_msg: None,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, is_err: bool) {
        self.toast_msg = Some((msg.into(), Instant::now(), is_err));
    }

    fn open_control_view(&mut self, machine_id: String) {
        self.control_machine_id = Some(machine_id.clone());
        self.remote_control_enabled = false;
        let mut st = self.state.lock().unwrap();
        st.set_focused_machine(Some(machine_id.clone()));
        let _ = st.send_to_agent(
            &machine_id,
            ServerToAgentMsg::Command {
                action: "list_processes".to_string(),
                message: String::new(),
                pid: 0,
                url: String::new(),
                shortcut: String::new(),
            },
        );
    }

    fn close_control_view(&mut self) {
        self.control_machine_id = None;
        self.remote_control_enabled = false;
        let mut st = self.state.lock().unwrap();
        st.set_focused_machine(None);
    }

    fn sync_textures(&mut self, ctx: &egui::Context) {
        let mut transfer_toast: Option<String> = None;
        {
            let mut st = self.state.lock().unwrap();
            if let Some(msg) = st.transfer_status_msg.take() {
                transfer_toast = Some(msg);
            }
            for (id, agent) in &st.live_agents {
                if let Some(frame) = &agent.latest_frame {
                    let needs_upload = match self.textures.get(id) {
                        Some((rev, _)) => *rev != frame.revision,
                        None => true,
                    };
                    if needs_upload && frame.width > 0 && frame.height > 0 {
                        let img = ColorImage::from_rgba_unmultiplied(
                            [frame.width, frame.height],
                            &frame.rgba,
                        );
                        let handle =
                            ctx.load_texture(format!("screen_{}", id), img, TextureOptions::LINEAR);
                        self.textures.insert(id.clone(), (frame.revision, handle));
                    }
                }
            }

            if let Some((w, h, ref rgba)) = st.host_thumb_rgba {
                let needs_host = self
                    .host_texture
                    .as_ref()
                    .map(|(rev, _)| *rev != st.host_thumb_rev)
                    .unwrap_or(true);
                if needs_host && w > 0 && h > 0 {
                    let img = ColorImage::from_rgba_unmultiplied([w, h], rgba);
                    let handle = ctx.load_texture("host_pc_thumb", img, TextureOptions::LINEAR);
                    self.host_texture = Some((st.host_thumb_rev, handle));
                }
            }

            if let Some((w, h, ref rgba)) = st.qr_rgba {
                let needs_qr = self
                    .qr_texture
                    .as_ref()
                    .map(|(rev, _)| *rev != st.qr_revision)
                    .unwrap_or(true);
                if needs_qr && w > 0 && h > 0 {
                    let img = ColorImage::from_rgba_unmultiplied([w, h], rgba);
                    let handle = ctx.load_texture("android_qr_tex", img, TextureOptions::NEAREST);
                    self.qr_texture = Some((st.qr_revision, handle));
                }
            }
        }
        if let Some(msg) = transfer_toast {
            self.show_toast(msg, false);
        }
    }

    fn render_login(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            let avail = ui.available_size();
            let card_w = 420.0_f32.min((avail.x - 32.0).max(280.0));
            let top_pad = ((avail.y - 440.0) * 0.5).max(16.0);

            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(top_pad);
                ui.vertical_centered(|ui| {
                    egui::Frame::new()
                        .fill(Color32::from_rgb(17, 24, 39))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(egui::Margin::same(24))
                        .show(ui, |ui| {
                            ui.set_width(card_w);
                            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("Rust PC Hub — Phòng Máy & S25 Ultra")
                                            .size(20.0)
                                            .strong()
                                            .color(Color32::from_rgb(96, 165, 250)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("Máy chủ quản lý phòng máy + điều khiển từ xa trên Android")
                                            .size(12.0)
                                            .color(Color32::from_rgb(148, 163, 184)),
                                    );
                                });
                                ui.add_space(12.0);

                                let (server_ip, port, running, err_opt, tunnel_url, mobile_pin) = {
                                    let st = self.state.lock().unwrap();
                                    (
                                        st.server_ip.clone(),
                                        st.config.port,
                                        st.server_running,
                                        st.server_error.clone(),
                                        st.tunnel_url.clone(),
                                        st.config.mobile_pin.clone(),
                                    )
                                };
                                let status_text = if running {
                                    format!("● Máy chủ Hub đang mở: http://{}:{}", server_ip, port)
                                } else {
                                    err_opt.unwrap_or_else(|| "Đang khởi động máy chủ...".to_string())
                                };
                                let status_col = if running {
                                    Color32::from_rgb(74, 222, 128)
                                } else {
                                    Color32::from_rgb(248, 113, 113)
                                };
                                ui.label(RichText::new(status_text).size(12.0).color(status_col));
                                if let Some(turl) = tunnel_url {
                                    ui.label(
                                        RichText::new(format!("● 4G/5G Android: {}", turl))
                                            .size(11.5)
                                            .color(Color32::from_rgb(56, 189, 248)),
                                    );
                                }
                                ui.label(
                                    RichText::new(format!("🔑 Mã PIN điện thoại S25 Ultra: {}", mobile_pin))
                                        .size(12.0)
                                        .color(Color32::from_rgb(250, 204, 21)),
                                );
                                ui.add_space(12.0);

                                ui.label("Tên đăng nhập Admin:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.login_user)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.add_space(8.0);

                                ui.label("Mật khẩu:");
                                let pass_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.login_pass)
                                        .password(true)
                                        .hint_text("Mặc định: admin@2026")
                                        .desired_width(f32::INFINITY),
                                );
                                let enter_pressed = pass_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));

                                if !self.login_err.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(&self.login_err)
                                            .color(Color32::from_rgb(248, 113, 113)),
                                    );
                                }

                                ui.add_space(14.0);
                                let clicked = ui
                                    .add_sized(
                                        [ui.available_width(), 38.0],
                                        egui::Button::new(
                                            RichText::new("Đăng nhập Bảng điều khiển")
                                                .size(14.0)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(Color32::from_rgb(37, 99, 235)),
                                    )
                                    .clicked();

                                if clicked || enter_pressed {
                                    let ok = {
                                        let mut st = self.state.lock().unwrap();
                                        if st.verify_login(self.login_user.trim(), &self.login_pass) {
                                            st.add_audit("ĐĂNG NHẬP", "Admin Desktop", "Đăng nhập thành công");
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if ok {
                                        self.logged_in = true;
                                        self.login_err.clear();
                                        self.login_pass.clear();
                                        self.show_toast("Đăng nhập quyền Admin thành công!", false);
                                    } else {
                                        self.login_err = "Sai tên đăng nhập hoặc mật khẩu Admin!".to_string();
                                    }
                                }

                                ui.add_space(10.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("Mật khẩu khởi tạo: admin / admin@2026")
                                            .size(11.5)
                                            .color(Color32::from_rgb(148, 163, 184)),
                                    );
                                });
                            });
                        });
                });
            });
        });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let (server_ip, port, server_ok, rooms, online_all, total_all, room_counts, has_tunnel) = {
            let st = self.state.lock().unwrap();
            let total_all = st.db.machines.len();
            let online_all = st.live_agents.values().filter(|a| a.online).count();
            let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
            for m in st.db.machines.values() {
                let entry = counts.entry(m.room_id.clone()).or_insert((0, 0));
                entry.1 += 1;
                if st.live_agents.get(&m.id).map(|a| a.online).unwrap_or(false) {
                    entry.0 += 1;
                }
            }
            (
                st.server_ip.clone(),
                st.config.port,
                st.server_running,
                st.db.rooms.clone(),
                online_all,
                total_all,
                counts,
                st.tunnel_url.is_some(),
            )
        };

        egui::SidePanel::left("sidebar_panel")
            .exact_width(256.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(17, 24, 39))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Rust PC Hub")
                        .size(18.0)
                        .strong()
                        .color(Color32::from_rgb(96, 165, 250)),
                );
                let dot_col = if server_ok {
                    Color32::from_rgb(34, 197, 94)
                } else {
                    Color32::from_rgb(239, 68, 68)
                };
                ui.label(
                    RichText::new(format!("● {}:{}", server_ip, port))
                        .size(12.0)
                        .color(dot_col),
                );
                ui.label(
                    RichText::new(if has_tunnel {
                        "● Android 4G/5G: Đang mở"
                    } else {
                        "○ Android 4G/5G: Chưa mở"
                    })
                    .size(11.5)
                    .color(if has_tunnel {
                        Color32::from_rgb(56, 189, 248)
                    } else {
                        Color32::from_rgb(148, 163, 184)
                    }),
                );

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                ui.label(
                    RichText::new("GIÁM SÁT PHÒNG MÁY")
                        .size(11.0)
                        .strong()
                        .color(Color32::from_rgb(100, 116, 139)),
                );
                ui.add_space(4.0);

                let all_selected =
                    self.active_tab == ActiveTab::Dashboard && self.selected_room == "all";
                if nav_button(
                    ui,
                    &format!("Tất cả phòng máy ({}/{})", online_all, total_all),
                    all_selected,
                ) {
                    self.active_tab = ActiveTab::Dashboard;
                    self.selected_room = "all".to_string();
                }

                egui::ScrollArea::vertical()
                    .id_salt("rooms_sidebar_scroll")
                    .max_height(210.0)
                    .show(ui, |ui| {
                        for r in &rooms {
                            let (on, tot) = room_counts.get(&r.id).copied().unwrap_or((0, 0));
                            let is_sel = self.active_tab == ActiveTab::Dashboard
                                && self.selected_room == r.id;
                            if nav_button(ui, &format!("• {} ({}/{})", r.name, on, tot), is_sel) {
                                self.active_tab = ActiveTab::Dashboard;
                                self.selected_room = r.id.clone();
                            }
                        }
                    });

                ui.add_space(4.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 30.0],
                        egui::Button::new("+ Thêm phòng máy mới"),
                    )
                    .clicked()
                {
                    self.show_add_room = true;
                }

                ui.add_space(14.0);
                ui.label(
                    RichText::new("ĐIỆN THOẠI & QUẢN TRỊ")
                        .size(11.0)
                        .strong()
                        .color(Color32::from_rgb(100, 116, 139)),
                );
                ui.add_space(4.0);

                if nav_button(
                    ui,
                    "📱 Điện thoại S25 Ultra (QR)",
                    self.active_tab == ActiveTab::Mobile,
                ) {
                    self.active_tab = ActiveTab::Mobile;
                }
                if nav_button(ui, "🔍 Dò mạng LAN", self.active_tab == ActiveTab::Scanner) {
                    self.active_tab = ActiveTab::Scanner;
                }
                if nav_button(
                    ui,
                    "📦 Triển khai máy nhánh",
                    self.active_tab == ActiveTab::Deploy,
                ) {
                    self.active_tab = ActiveTab::Deploy;
                }
                if nav_button(
                    ui,
                    "📜 Nhật ký can thiệp",
                    self.active_tab == ActiveTab::Audit,
                ) {
                    self.active_tab = ActiveTab::Audit;
                }
                if nav_button(
                    ui,
                    "📒 Tài khoản & Bảo trì",
                    self.active_tab == ActiveTab::AccountsNotes,
                ) {
                    self.active_tab = ActiveTab::AccountsNotes;
                }
                if nav_button(
                    ui,
                    "🔐 Cài đặt bảo mật",
                    self.active_tab == ActiveTab::Security,
                ) {
                    self.active_tab = ActiveTab::Security;
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("● Admin")
                                .strong()
                                .color(Color32::from_rgb(74, 222, 128)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Đăng xuất").clicked() {
                                self.close_control_view();
                                self.logged_in = false;
                            }
                        });
                    });
                    ui.separator();
                });
            });
    }

    fn render_mobile_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let (server_ip, port, tunnel_url, tunnel_status, mobile_pin, host_mac) = {
            let st = self.state.lock().unwrap();
            (
                st.server_ip.clone(),
                st.config.port,
                st.tunnel_url.clone(),
                st.tunnel_status.clone(),
                st.config.mobile_pin.clone(),
                st.host_mac.clone(),
            )
        };
        let lan_url = format!("http://{}:{}", server_ip, port);

        ui.label(
            RichText::new("Kết nối Điện thoại Samsung S25 Ultra (Android PWA)")
                .size(22.0)
                .strong(),
        );
        ui.label(
            RichText::new("Quét mã QR bằng Camera S25 Ultra -> Mở trên Chrome -> Chọn '📲 Cài App' để dùng như phần mềm Android chính thức.")
                .size(12.5)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(14.0);

        ui.horizontal_top(|ui| {
            // Left: QR Card
            egui::Frame::new()
                .fill(Color32::from_rgb(17, 24, 39))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(18))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("MÃ QR KẾT NỐI NHANH").strong().size(14.0));
                        ui.add_space(8.0);
                        if let Some((_, tex)) = &self.qr_texture {
                            ui.image((tex.id(), Vec2::new(240.0, 240.0)));
                        } else {
                            ui.label("Đang tạo mã QR...");
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!("🔑 MÃ PIN: {}", mobile_pin))
                                .size(16.0)
                                .strong()
                                .color(Color32::from_rgb(250, 204, 21)),
                        );
                    });
                });

            ui.add_space(14.0);

            // Right: Connection Info & Tunnel Controls
            egui::Frame::new()
                .fill(Color32::from_rgb(17, 24, 39))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - 8.0).max(320.0));
                    ui.label(RichText::new("1. Đường truyền 4G / 5G ngoài văn phòng (HTTPS)").strong().size(15.0));
                    ui.label(
                        RichText::new(&tunnel_status)
                            .size(12.0)
                            .color(if tunnel_url.is_some() {
                                Color32::from_rgb(74, 222, 128)
                            } else {
                                Color32::from_rgb(250, 204, 21)
                            }),
                    );
                    ui.add_space(6.0);

                    if let Some(ref turl) = tunnel_url {
                        let mut u_edit = turl.clone();
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut u_edit)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width((ui.available_width() - 105.0).max(200.0)),
                            );
                            if ui.button("Sao chép").clicked() {
                                ctx.copy_text(turl.clone());
                                self.show_toast("Đã sao chép Link HTTPS 4G/5G!", false);
                            }
                        });
                    }

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("🌐 Bật / Làm mới Tunnel 4G/5G").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .clicked()
                        {
                            tunnel::start_tunnel(self.state.clone());
                            self.show_toast("Đang khởi tạo Cloudflare HTTPS Tunnel...", false);
                        }
                        if ui.button("Tắt Tunnel").clicked() {
                            tunnel::stop_tunnel();
                            tunnel::update_qr_and_tunnel_info(&self.state, &lan_url, false);
                            {
                                let mut st = self.state.lock().unwrap();
                                st.tunnel_url = None;
                                st.tunnel_status = "Đã tắt Tunnel 4G/5G (chỉ dùng LAN/Wi-Fi).".to_string();
                            }
                            self.show_toast("Đã tắt Cloudflare Tunnel", false);
                        }
                    });

                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(RichText::new("2. Địa chỉ mạng Wi-Fi / LAN nội bộ").strong().size(15.0));
                    let mut l_edit = lan_url.clone();
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut l_edit)
                                .font(egui::TextStyle::Monospace)
                                .desired_width((ui.available_width() - 105.0).max(200.0)),
                        );
                        if ui.button("Sao chép").clicked() {
                            ctx.copy_text(lan_url.clone());
                            self.show_toast("Đã sao chép Link LAN!", false);
                        }
                    });
                    if ui.button("Hiển thị QR theo mạng Wi-Fi LAN").clicked() {
                        tunnel::update_qr_and_tunnel_info(&self.state, &lan_url, false);
                        self.show_toast("Đã cập nhật mã QR sang địa chỉ LAN!", false);
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("Địa chỉ MAC máy chủ Hub (cho Wake-on-LAN): {}", if host_mac.is_empty() { "Đang dò" } else { &host_mac }))
                            .size(12.0)
                            .color(Color32::from_rgb(148, 163, 184)),
                    );
                });
        });
    }

    fn render_dashboard(&mut self, ui: &mut egui::Ui) {
        let (room_title, room_sub, rooms_count, machines_snapshot) = {
            let st = self.state.lock().unwrap();
            let (title, sub) = if self.selected_room == "all" {
                (
                    "Tất cả phòng máy".to_string(),
                    "Theo dõi trực tiếp màn hình máy nhánh và điều khiển từ Windows 10 hoặc S25 Ultra".to_string(),
                )
            } else if let Some(r) = st.db.rooms.iter().find(|r| r.id == self.selected_room) {
                (
                    r.name.clone(),
                    format!("{} • {}", r.subnet, r.description),
                )
            } else {
                ("Phòng máy".to_string(), String::new())
            };

            let mut list: Vec<(MachineRecord, bool, bool, u32, u32, String, String)> = Vec::new();
            for m in st.db.machines.values() {
                if self.selected_room != "all" && m.room_id != self.selected_room {
                    continue;
                }
                let (online, locked, cpu, ram, win, user) =
                    if let Some(a) = st.live_agents.get(&m.id) {
                        (
                            a.online,
                            a.locked,
                            a.cpu,
                            a.ram_pct,
                            a.active_window.clone(),
                            a.os_user.clone(),
                        )
                    } else {
                        (false, false, 0, 0, String::new(), m.os_user.clone())
                    };
                list.push((m.clone(), online, locked, cpu, ram, win, user));
            }
            list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
            (title, sub, st.db.rooms.len(), list)
        };

        // Top Header + Bulk Room Actions (including Batch Wake-on-LAN & Shutdown)
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(&room_title).size(22.0).strong());
                ui.label(
                    RichText::new(&room_sub)
                        .size(12.5)
                        .color(Color32::from_rgb(148, 163, 184)),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("+ Thêm máy mới").color(Color32::WHITE))
                            .fill(Color32::from_rgb(37, 99, 235)),
                    )
                    .clicked()
                {
                    let def_room = {
                        let st = self.state.lock().unwrap();
                        if self.selected_room == "all" {
                            st.db.rooms.first().map(|r| r.id.clone()).unwrap_or_else(|| "room-01".to_string())
                        } else {
                            self.selected_room.clone()
                        }
                    };
                    self.add_m_room_id = def_room;
                    self.add_m_seat_str.clear();
                    self.show_add_machine = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("📤 Gửi tệp / Cài PM").color(Color32::WHITE))
                            .fill(Color32::from_rgb(79, 70, 229)),
                    )
                    .clicked()
                {
                    self.show_room_push = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("⏻ Tắt phòng").color(Color32::WHITE))
                            .fill(Color32::from_rgb(185, 28, 28)),
                    )
                    .clicked()
                {
                    let msg = {
                        let mut st = self.state.lock().unwrap();
                        st.dispatch_room_command(&self.selected_room, "shutdown", "", "")
                    };
                    match msg {
                        Ok(m) => self.show_toast(m, false),
                        Err(e) => self.show_toast(e, true),
                    }
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("⚡ Bật cả phòng (WoL)").color(Color32::WHITE))
                            .fill(Color32::from_rgb(2, 132, 199)),
                    )
                    .clicked()
                {
                    let msg = {
                        let mut st = self.state.lock().unwrap();
                        st.dispatch_room_command(&self.selected_room, "wol", "", "")
                    };
                    match msg {
                        Ok(m) => self.show_toast(m, false),
                        Err(e) => self.show_toast(e, true),
                    }
                }
                if ui
                    .add(
                        egui::Button::new("Gửi thông báo")
                            .fill(Color32::from_rgb(51, 65, 85)),
                    )
                    .clicked()
                {
                    self.alert_dialog = Some(AlertDialog {
                        target_id: None,
                        is_lock_dialog: false,
                        title: format!("Gửi thông báo tới: {}", room_title),
                        message: String::new(),
                    });
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Mở khóa phòng").color(Color32::WHITE))
                            .fill(Color32::from_rgb(22, 163, 74)),
                    )
                    .clicked()
                {
                    let count = self.broadcast_room_action("unlock", "");
                    self.show_toast(format!("Đã mở khóa {} máy đang hoạt động", count), false);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Khóa phòng").color(Color32::WHITE))
                            .fill(Color32::from_rgb(217, 119, 6)),
                    )
                    .clicked()
                {
                    self.alert_dialog = Some(AlertDialog {
                        target_id: None,
                        is_lock_dialog: true,
                        title: format!("Khóa màn hình cả phòng: {}", room_title),
                        message: "Quản trị viên đang tạm khóa màn hình cả phòng máy.".to_string(),
                    });
                }
            });
        });

        ui.add_space(12.0);

        let total = machines_snapshot.len();
        let online = machines_snapshot.iter().filter(|x| x.1).count();
        let locked = machines_snapshot.iter().filter(|x| x.1 && x.2).count();

        ui.columns(4, |cols| {
            kpi_card(
                &mut cols[0],
                "Đang hoạt động (Live)",
                &online.to_string(),
                Color32::from_rgb(34, 197, 94),
            );
            kpi_card(
                &mut cols[1],
                "Tổng số máy quản lý",
                &total.to_string(),
                Color32::from_rgb(241, 245, 249),
            );
            kpi_card(
                &mut cols[2],
                "Đang tạm khóa",
                &locked.to_string(),
                Color32::from_rgb(245, 158, 11),
            );
            kpi_card(
                &mut cols[3],
                "Số phòng máy",
                &rooms_count.to_string(),
                Color32::from_rgb(56, 189, 248),
            );
        });

        ui.add_space(12.0);

        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut self.view_mode,
                DashboardViewMode::Classroom40,
                "🏫 Sơ đồ 1 GV + 40 SV",
            );
            ui.selectable_value(
                &mut self.view_mode,
                DashboardViewMode::Cards,
                "🔲 Thẻ chi tiết",
            );
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .hint_text("Tìm tên máy, IP, user, cửa sổ...")
                    .desired_width(220.0),
            );
            ui.selectable_value(&mut self.status_filter, StatusFilter::All, "Tất cả");
            ui.selectable_value(&mut self.status_filter, StatusFilter::Online, "Trực tuyến");
            ui.selectable_value(&mut self.status_filter, StatusFilter::Offline, "Ngoại tuyến");
            if self.view_mode == DashboardViewMode::Cards {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::Slider::new(&mut self.card_width, 230.0..=450.0).text("Cỡ ô"));
                });
            }
        });

        ui.add_space(10.0);

        if self.view_mode == DashboardViewMode::Classroom40 {
            self.render_classroom_40(ui, &machines_snapshot);
            return;
        }

        let q = self.search_query.to_lowercase();
        let filtered: Vec<_> = machines_snapshot
            .into_iter()
            .filter(|(m, on, _, _, _, win, user)| {
                let st_ok = match self.status_filter {
                    StatusFilter::All => true,
                    StatusFilter::Online => *on,
                    StatusFilter::Offline => !*on,
                };
                if !st_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                m.name.to_lowercase().contains(&q)
                    || m.ip.to_lowercase().contains(&q)
                    || win.to_lowercase().contains(&q)
                    || user.to_lowercase().contains(&q)
            })
            .collect();

        if filtered.is_empty() {
            egui::Frame::new()
                .fill(Color32::from_rgb(17, 24, 39))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(28))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Chưa có máy nào khớp bộ lọc. Vào mục 'Triển khai máy nhánh' hoặc 'Dò mạng LAN'.")
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    });
                });
            return;
        }

        let avail_w = ui.available_width().max(260.0);
        let spacing = 14.0;
        let cols = ((avail_w + spacing) / (self.card_width + spacing))
            .floor()
            .max(1.0) as usize;
        let actual_card_w = (avail_w - spacing * (cols as f32 - 1.0)) / cols as f32;

        let mut action_open: Option<String> = None;
        let mut action_lock_toggle: Option<(String, String, bool)> = None;
        let mut action_alert: Option<(String, String)> = None;
        let mut action_wol: Option<String> = None;
        let mut action_shutdown: Option<String> = None;
        let mut action_delete: Option<String> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            for row_chunk in filtered.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for (m, online, locked, cpu, ram, win, user) in row_chunk {
                        let border_col = if *online && *locked {
                            Color32::from_rgb(245, 158, 11)
                        } else if *online {
                            Color32::from_rgb(34, 197, 94)
                        } else {
                            Color32::from_rgb(51, 65, 85)
                        };

                        egui::Frame::new()
                            .fill(Color32::from_rgb(17, 24, 39))
                            .stroke(Stroke::new(1.2_f32, border_col))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(actual_card_w - 22.0);
                                let thumb_w = ui.available_width();
                                let thumb_h = (thumb_w * 9.0 / 16.0).round();

                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(thumb_w, thumb_h),
                                    egui::Sense::click(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(6),
                                    Color32::from_rgb(2, 6, 23),
                                );

                                if *online {
                                    if let Some((_, tex)) = self.textures.get(&m.id) {
                                        ui.painter().image(
                                            tex.id(),
                                            rect,
                                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "Đang chờ khung hình...",
                                            egui::FontId::proportional(13.0),
                                            Color32::from_rgb(148, 163, 184),
                                        );
                                    }
                                    if *locked {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(6),
                                            Color32::from_rgba_unmultiplied(180, 83, 9, 145),
                                        );
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "ĐANG BỊ KHÓA",
                                            egui::FontId::proportional(15.0),
                                            Color32::from_rgb(254, 243, 199),
                                        );
                                    }
                                    if resp.clicked() {
                                        action_open = Some(m.id.clone());
                                    }
                                } else {
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "Ngoại tuyến / Đã tắt",
                                        egui::FontId::proportional(13.0),
                                        Color32::from_rgb(100, 116, 139),
                                    );
                                }

                                let (badge_txt, badge_col) = if *online && *locked {
                                    ("● ĐANG KHÓA", Color32::from_rgb(251, 191, 36))
                                } else if *online {
                                    ("● TRỰC TUYẾN", Color32::from_rgb(74, 222, 128))
                                } else {
                                    ("● NGOẠI TUYẾN", Color32::from_rgb(148, 163, 184))
                                };
                                let badge_rect = Rect::from_min_size(
                                    rect.min + Vec2::new(6.0, 6.0),
                                    Vec2::new(98.0, 20.0),
                                );
                                ui.painter().rect_filled(
                                    badge_rect,
                                    CornerRadius::same(5),
                                    Color32::from_rgba_unmultiplied(2, 6, 23, 210),
                                );
                                ui.painter().text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    badge_txt,
                                    egui::FontId::proportional(10.5),
                                    badge_col,
                                );

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&m.name).strong().size(14.0));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(&m.ip)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(Color32::from_rgb(56, 189, 248)),
                                            );
                                        },
                                    );
                                });

                                let win_label = if *online {
                                    if win.is_empty() {
                                        "Màn hình Desktop".to_string()
                                    } else {
                                        truncate_str(win, 36)
                                    }
                                } else {
                                    truncate_str(&m.note, 36)
                                };
                                ui.label(
                                    RichText::new(win_label)
                                        .size(11.5)
                                        .color(Color32::from_rgb(203, 213, 225)),
                                );

                                ui.label(
                                    RichText::new(format!(
                                        "User: {}  |  CPU: {}%  |  RAM: {}%",
                                        if user.is_empty() { "-" } else { user.as_str() },
                                        if *online { cpu.to_string() } else { "-".into() },
                                        if *online { ram.to_string() } else { "-".into() }
                                    ))
                                    .size(11.0)
                                    .color(Color32::from_rgb(148, 163, 184)),
                                );

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if *online {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Điều khiển")
                                                        .size(11.5)
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(37, 99, 235)),
                                            )
                                            .clicked()
                                        {
                                            action_open = Some(m.id.clone());
                                        }
                                        let lock_lbl = if *locked { "Mở" } else { "Khóa" };
                                        let lock_bg = if *locked {
                                            Color32::from_rgb(22, 163, 74)
                                        } else {
                                            Color32::from_rgb(217, 119, 6)
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(lock_lbl)
                                                        .size(11.5)
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(lock_bg),
                                            )
                                            .clicked()
                                        {
                                            action_lock_toggle =
                                                Some((m.id.clone(), m.name.clone(), !*locked));
                                        }
                                        if ui.button(RichText::new("Nhắn").size(11.5)).clicked() {
                                            action_alert = Some((m.id.clone(), m.name.clone()));
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Tắt")
                                                        .size(11.0)
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(185, 28, 28)),
                                            )
                                            .clicked()
                                        {
                                            action_shutdown = Some(m.id.clone());
                                        }
                                    } else if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("⚡ Bật máy (WoL)")
                                                    .size(11.5)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(Color32::from_rgb(22, 163, 74)),
                                        )
                                        .clicked()
                                    {
                                        action_wol = Some(m.id.clone());
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button(RichText::new("Xóa").size(11.0)).clicked() {
                                                action_delete = Some(m.id.clone());
                                            }
                                        },
                                    );
                                });
                            });
                    }
                });
                ui.add_space(spacing);
            }
        });

        if let Some(id) = action_open {
            self.open_control_view(id);
        }
        if let Some((id, name, should_lock)) = action_lock_toggle {
            if should_lock {
                self.alert_dialog = Some(AlertDialog {
                    target_id: Some(id),
                    is_lock_dialog: true,
                    title: format!("Khóa màn hình máy: {}", name),
                    message: "Máy tính đang được Quản trị viên tạm khóa để kiểm tra.".to_string(),
                });
            } else {
                self.send_machine_cmd(&id, "unlock", "", 0, "", "");
                self.show_toast(format!("Đã mở khóa máy {}", name), false);
            }
        }
        if let Some((id, name)) = action_alert {
            self.alert_dialog = Some(AlertDialog {
                target_id: Some(id),
                is_lock_dialog: false,
                title: format!("Gửi thông báo tới: {}", name),
                message: String::new(),
            });
        }
        if let Some(id) = action_wol {
            let res = {
                let mut st = self.state.lock().unwrap();
                st.dispatch_command_to_target(&id, "wol", "", 0, "", "")
            };
            match res {
                Ok(msg) => self.show_toast(msg, false),
                Err(e) => self.show_toast(e, true),
            }
        }
        if let Some(id) = action_shutdown {
            self.send_machine_cmd(&id, "shutdown", "", 0, "", "");
            self.show_toast("Đã gửi lệnh tắt máy sau 15 giây!", false);
        }
        if let Some(id) = action_delete {
            {
                let mut st = self.state.lock().unwrap();
                st.db.machines.remove(&id);
                st.save_db();
            }
            self.show_toast(format!("Đã xóa {} khỏi danh sách", id), false);
        }
    }

    fn render_classroom_40(
        &mut self,
        ui: &mut egui::Ui,
        machines_snapshot: &[(MachineRecord, bool, bool, u32, u32, String, String)],
    ) {
        let (host_name, server_ip, host_cpu, host_ram, host_win) = {
            let st = self.state.lock().unwrap();
            (
                st.host_name.clone(),
                st.server_ip.clone(),
                st.host_cpu,
                st.host_ram,
                st.host_window.clone(),
            )
        };

        // 1. HÀNG MÁY GIÁO VIÊN (CHỦ HUB)
        egui::Frame::new()
            .fill(Color32::from_rgb(19, 30, 56))
            .stroke(Stroke::new(1.6_f32, Color32::from_rgb(99, 102, 241)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let thumb_w = 160.0_f32;
                    let thumb_h = 90.0_f32;
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(thumb_w, thumb_h), egui::Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(6),
                        Color32::from_rgb(2, 6, 23),
                    );
                    if let Some((_, tex)) = &self.host_texture {
                        ui.painter().image(
                            tex.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }

                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("👨‍🏫 MÁY GIÁO VIÊN (MÁY CHỦ HUB)")
                                    .strong()
                                    .size(14.5)
                                    .color(Color32::from_rgb(165, 180, 252)),
                            );
                            ui.label(
                                RichText::new("● TRỰC TUYẾN")
                                    .strong()
                                    .size(12.0)
                                    .color(Color32::from_rgb(74, 222, 128)),
                            );
                        });
                        ui.label(
                            RichText::new(format!(
                                "{}  •  IP: {}  •  CPU: {}%  •  RAM: {}%",
                                host_name, server_ip, host_cpu, host_ram
                            ))
                            .size(12.5),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Đang mở: {}",
                                if host_win.is_empty() {
                                    "Desktop"
                                } else {
                                    &host_win
                                }
                            ))
                            .size(11.5)
                            .color(Color32::from_rgb(148, 163, 184)),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("📤 Chuyển dữ liệu / Cài PM xuống 40 máy")
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(79, 70, 229)),
                                )
                                .clicked()
                            {
                                self.show_room_push = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+ Thêm máy sinh viên mới")
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(37, 99, 235)),
                                )
                                .clicked()
                            {
                                let def_room = {
                                    let st = self.state.lock().unwrap();
                                    if self.selected_room == "all" {
                                        st.db
                                            .rooms
                                            .first()
                                            .map(|r| r.id.clone())
                                            .unwrap_or_else(|| "room-01".to_string())
                                    } else {
                                        self.selected_room.clone()
                                    }
                                };
                                self.add_m_room_id = def_room;
                                self.add_m_seat_str.clear();
                                self.show_add_machine = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("❄ Đóng băng cả phòng")
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(14, 116, 144)),
                                )
                                .clicked()
                            {
                                let count = self.broadcast_room_action("freeze", "");
                                self.show_toast(
                                    format!("Đã ĐÓNG BĂNG thao tác {} máy đang hoạt động!", count),
                                    false,
                                );
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("☀ Mở đóng băng").color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(22, 163, 74)),
                                )
                                .clicked()
                            {
                                let count = self.broadcast_room_action("unfreeze", "");
                                self.show_toast(
                                    format!("Đã MỞ ĐÓNG BĂNG {} máy đang hoạt động!", count),
                                    false,
                                );
                            }
                        });
                    });
                });
            });

        ui.add_space(10.0);
        ui.label(
            RichText::new("👨‍🎓 SƠ ĐỒ 40 MÁY SINH VIÊN (Bấm vào từng máy để xem & can thiệp trực tiếp)")
                .strong()
                .size(12.5)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(6.0);

        // Map 40 seats: prioritize machines with explicit seat 1..=40, then fill unseated machines into remaining slots
        let mut slots: Vec<Option<&(MachineRecord, bool, bool, u32, u32, String, String)>> =
            vec![None; 40];
        let mut overflow = Vec::new();
        for item in machines_snapshot {
            let s = item.0.seat as usize;
            if (1..=40).contains(&s) && slots[s - 1].is_none() {
                slots[s - 1] = Some(item);
            } else {
                overflow.push(item);
            }
        }
        for item in overflow {
            if let Some(empty_slot) = slots.iter_mut().find(|x| x.is_none()) {
                *empty_slot = Some(item);
            }
        }

        let avail_w = ui.available_width().max(640.0);
        let cols: usize = if avail_w >= 1040.0 {
            8
        } else if avail_w >= 780.0 {
            5
        } else {
            4
        };
        let spacing = 8.0_f32;
        let cell_w = (avail_w - spacing * (cols as f32 - 1.0)) / cols as f32;

        let mut action_open: Option<String> = None;
        let mut action_wol: Option<String> = None;
        let mut action_shutdown: Option<String> = None;
        let mut action_lock_toggle: Option<(String, String, bool)> = None;
        let mut action_freeze_toggle: Option<(String, String, bool)> = None;
        let mut action_add_seat: Option<usize> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (row_idx, chunk) in slots.chunks(cols).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for (col_idx, slot) in chunk.iter().enumerate() {
                        let seat_no = row_idx * cols + col_idx + 1;
                        match slot {
                            Some((m, online, locked, cpu, ram, _win, _user)) => {
                                let frozen = {
                                    let st = self.state.lock().unwrap();
                                    st.live_agents.get(&m.id).map(|a| a.frozen).unwrap_or(false)
                                };
                                let border_col = if *online && *locked {
                                    Color32::from_rgb(245, 158, 11)
                                } else if *online && frozen {
                                    Color32::from_rgb(56, 189, 248)
                                } else if *online {
                                    Color32::from_rgb(34, 197, 94)
                                } else {
                                    Color32::from_rgb(51, 65, 85)
                                };
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(17, 24, 39))
                                    .stroke(Stroke::new(1.1_f32, border_col))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.set_width(cell_w - 14.0);
                                        let tw = ui.available_width();
                                        let th = (tw * 9.0 / 16.0).round().max(46.0);
                                        let (rect, resp) = ui.allocate_exact_size(
                                            Vec2::new(tw, th),
                                            egui::Sense::click(),
                                        );
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(4),
                                            Color32::from_rgb(2, 6, 23),
                                        );
                                        if *online {
                                            if let Some((_, tex)) = self.textures.get(&m.id) {
                                                ui.painter().image(
                                                    tex.id(),
                                                    rect,
                                                    Rect::from_min_max(
                                                        Pos2::ZERO,
                                                        Pos2::new(1.0, 1.0),
                                                    ),
                                                    Color32::WHITE,
                                                );
                                            }
                                            if *locked {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    CornerRadius::same(4),
                                                    Color32::from_rgba_unmultiplied(
                                                        180, 83, 9, 145,
                                                    ),
                                                );
                                            }
                                            if resp.clicked() {
                                                action_open = Some(m.id.clone());
                                            }
                                        } else {
                                            ui.painter().text(
                                                rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                "Offline",
                                                egui::FontId::proportional(11.0),
                                                Color32::from_rgb(100, 116, 139),
                                            );
                                        }

                                        // Seat label top-left
                                        let seat_tag = format!("M{:02}", seat_no);
                                        let b_rect = Rect::from_min_size(
                                            rect.min + Vec2::new(3.0, 3.0),
                                            Vec2::new(32.0, 16.0),
                                        );
                                        ui.painter().rect_filled(
                                            b_rect,
                                            CornerRadius::same(3),
                                            Color32::from_rgba_unmultiplied(2, 6, 23, 210),
                                        );
                                        ui.painter().text(
                                            b_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            seat_tag,
                                            egui::FontId::proportional(10.0),
                                            border_col,
                                        );

                                        ui.add_space(3.0);
                                        ui.label(
                                            RichText::new(truncate_str(&m.name, 14))
                                                .strong()
                                                .size(11.0),
                                        );
                                        ui.label(
                                            RichText::new(if *online {
                                                format!("C:{}% R:{}%", cpu, ram)
                                            } else {
                                                m.ip.clone()
                                            })
                                            .size(10.0)
                                            .color(Color32::from_rgb(148, 163, 184)),
                                        );

                                        ui.horizontal(|ui| {
                                            if *online {
                                                if ui.small_button("🖥").on_hover_text("Can thiệp trực tiếp").clicked() {
                                                    action_open = Some(m.id.clone());
                                                }
                                                if ui.small_button(if frozen { "☀" } else { "❄" }).on_hover_text(if frozen { "Mở đóng băng" } else { "Đóng băng chuột/phím" }).clicked() {
                                                    action_freeze_toggle = Some((m.id.clone(), m.name.clone(), !frozen));
                                                }
                                                if ui.small_button(if *locked { "🔓" } else { "🔒" }).on_hover_text("Khóa / Mở khóa").clicked() {
                                                    action_lock_toggle = Some((m.id.clone(), m.name.clone(), !*locked));
                                                }
                                                if ui.small_button("⏻").on_hover_text("Tắt máy").clicked() {
                                                    action_shutdown = Some(m.id.clone());
                                                }
                                            } else if ui.small_button("⚡ Bật").on_hover_text("Bật máy từ xa (WoL)").clicked() {
                                                action_wol = Some(m.id.clone());
                                            }
                                        });
                                    });
                            }
                            None => {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(13, 19, 32))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.set_width(cell_w - 14.0);
                                        let tw = ui.available_width();
                                        let th = (tw * 9.0 / 16.0).round().max(46.0);
                                        ui.allocate_exact_size(
                                            Vec2::new(tw, th * 0.55),
                                            egui::Sense::hover(),
                                        );
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new(format!("Máy {:02} — Trống", seat_no))
                                                    .size(11.0)
                                                    .color(Color32::from_rgb(100, 116, 139)),
                                            );
                                            if ui.small_button("+ Thêm").clicked() {
                                                action_add_seat = Some(seat_no);
                                            }
                                        });
                                        ui.add_space(16.0);
                                    });
                            }
                        }
                    }
                });
                ui.add_space(spacing);
            }
        });

        if let Some(id) = action_open {
            self.open_control_view(id);
        }
        if let Some((id, name, should_lock)) = action_lock_toggle {
            if should_lock {
                self.alert_dialog = Some(AlertDialog {
                    target_id: Some(id),
                    is_lock_dialog: true,
                    title: format!("Khóa màn hình máy: {}", name),
                    message: "Máy tính đang được Quản trị viên tạm khóa.".to_string(),
                });
            } else {
                self.send_machine_cmd(&id, "unlock", "", 0, "", "");
                self.show_toast(format!("Đã mở khóa máy {}", name), false);
            }
        }
        if let Some((id, name, should_freeze)) = action_freeze_toggle {
            let act = if should_freeze { "freeze" } else { "unfreeze" };
            self.send_machine_cmd(&id, act, "", 0, "", "");
            self.show_toast(
                if should_freeze {
                    format!("Đã đóng băng thao tác máy {}", name)
                } else {
                    format!("Đã mở đóng băng máy {}", name)
                },
                false,
            );
        }
        if let Some(id) = action_wol {
            let res = {
                let mut st = self.state.lock().unwrap();
                st.dispatch_command_to_target(&id, "wol", "", 0, "", "")
            };
            match res {
                Ok(msg) => self.show_toast(msg, false),
                Err(e) => self.show_toast(e, true),
            }
        }
        if let Some(id) = action_shutdown {
            self.send_machine_cmd(&id, "shutdown", "", 0, "", "");
            self.show_toast("Đã gửi lệnh tắt máy sau 15 giây!", false);
        }
        if let Some(seat_no) = action_add_seat {
            let def_room = {
                let st = self.state.lock().unwrap();
                if self.selected_room == "all" {
                    st.db.rooms.first().map(|r| r.id.clone()).unwrap_or_else(|| "room-01".to_string())
                } else {
                    self.selected_room.clone()
                }
            };
            self.add_m_room_id = def_room;
            self.add_m_seat_str = seat_no.to_string();
            self.show_add_machine = true;
        }
    }

    fn render_control_view(&mut self, ctx: &egui::Context) {
        let machine_id = match &self.control_machine_id {
            Some(id) => id.clone(),
            None => return,
        };

        let (m_name, m_ip, online, locked, cpu, ram, win, user, current_room_id, rooms, procs) = {
            let st = self.state.lock().unwrap();
            let rec = st.db.machines.get(&machine_id).cloned();
            let (on, lk, cpu, ram, win, user, procs) =
                if let Some(a) = st.live_agents.get(&machine_id) {
                    (
                        a.online,
                        a.locked,
                        a.cpu,
                        a.ram_pct,
                        a.active_window.clone(),
                        a.os_user.clone(),
                        a.processes.clone(),
                    )
                } else {
                    (false, false, 0, 0, String::new(), String::new(), Vec::new())
                };
            (
                rec.as_ref()
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| machine_id.clone()),
                rec.as_ref().map(|r| r.ip.clone()).unwrap_or_default(),
                on,
                lk,
                cpu,
                ram,
                win,
                user,
                rec.as_ref()
                    .map(|r| r.room_id.clone())
                    .unwrap_or_else(|| "room-01".to_string()),
                st.db.rooms.clone(),
                procs,
            )
        };

        egui::TopBottomPanel::top("control_topbar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(17, 24, 39))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                    .inner_margin(egui::Margin::same(10)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("← Quay lại bảng lưới").clicked() {
                        self.close_control_view();
                        return;
                    }
                    ui.separator();
                    let dot_col = if online {
                        Color32::from_rgb(34, 197, 94)
                    } else {
                        Color32::from_rgb(239, 68, 68)
                    };
                    ui.label(RichText::new("●").color(dot_col));
                    ui.label(RichText::new(&m_name).strong().size(15.0));
                    ui.label(
                        RichText::new(format!(
                            "{}  |  User: {}  |  CPU {}%  |  RAM {}%  |  {}",
                            m_ip,
                            user,
                            cpu,
                            ram,
                            truncate_str(&win, 40)
                        ))
                        .size(12.0)
                        .color(Color32::from_rgb(148, 163, 184)),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Bảng lệnh").clicked() {
                            self.show_side_drawer = !self.show_side_drawer;
                        }
                        if ui.button("Chụp ảnh").clicked() {
                            let res = {
                                let st = self.state.lock().unwrap();
                                st.save_snapshot(&machine_id)
                            };
                            match res {
                                Ok(path) => self.show_toast(
                                    format!("Đã lưu ảnh: {}", path.display()),
                                    false,
                                ),
                                Err(e) => self.show_toast(e, true),
                            }
                        }
                        if ui.button("Nhắn tin").clicked() {
                            self.alert_dialog = Some(AlertDialog {
                                target_id: Some(machine_id.clone()),
                                is_lock_dialog: false,
                                title: format!("Gửi thông báo tới {}", m_name),
                                message: String::new(),
                            });
                        }
                        let lock_btn = egui::Button::new(
                            RichText::new(if locked {
                                "Mở khóa màn hình"
                            } else {
                                "Khóa màn hình"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(if locked {
                            Color32::from_rgb(22, 163, 74)
                        } else {
                            Color32::from_rgb(217, 119, 6)
                        });
                        if ui.add(lock_btn).clicked() {
                            if locked {
                                self.send_machine_cmd(&machine_id, "unlock", "", 0, "", "");
                                self.show_toast("Đã mở khóa màn hình", false);
                            } else {
                                self.alert_dialog = Some(AlertDialog {
                                    target_id: Some(machine_id.clone()),
                                    is_lock_dialog: true,
                                    title: format!("Khóa màn hình {}", m_name),
                                    message: "Máy tính đang được Quản trị viên tạm khóa."
                                        .to_string(),
                                });
                            }
                        }

                        let ctrl_fill = if self.remote_control_enabled {
                            Color32::from_rgb(220, 38, 38)
                        } else {
                            Color32::from_rgb(51, 65, 85)
                        };
                        let ctrl_text = if self.remote_control_enabled {
                            "● ĐANG CAN THIỆP CHUỘT & PHÍM (Bấm tắt)"
                        } else {
                            "Bật Can thiệp Chuột & Bàn phím"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(ctrl_text).strong().color(Color32::WHITE),
                                )
                                .fill(ctrl_fill),
                            )
                            .clicked()
                        {
                            self.remote_control_enabled = !self.remote_control_enabled;
                        }
                    });
                });
            });

        if self.show_side_drawer {
            egui::SidePanel::right("control_drawer")
                .exact_width(300.0)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(17, 24, 39))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                        .inner_margin(egui::Margin::same(12)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Ứng dụng đang mở").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Tải lại").clicked() {
                                self.send_machine_cmd(
                                    &machine_id,
                                    "list_processes",
                                    "",
                                    0,
                                    "",
                                    "",
                                );
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let mut kill_pid: Option<(u32, String)> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("proc_scroll")
                        .max_height(230.0)
                        .show(ui, |ui| {
                            if procs.is_empty() {
                                ui.label(
                                    RichText::new("Bấm 'Tải lại' để xem ứng dụng trên máy nhánh.")
                                        .size(11.5)
                                        .color(Color32::from_rgb(148, 163, 184)),
                                );
                            }
                            for p in &procs {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(30, 41, 59))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_max_width(205.0);
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} ({:.0} MB)",
                                                        p.name, p.mem_mb
                                                    ))
                                                    .strong()
                                                    .size(12.0),
                                                );
                                                ui.label(
                                                    RichText::new(truncate_str(&p.title, 30))
                                                        .size(11.0)
                                                        .color(Color32::from_rgb(148, 163, 184)),
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("Tắt")
                                                                    .size(11.0)
                                                                    .color(Color32::WHITE),
                                                            )
                                                            .fill(Color32::from_rgb(220, 38, 38)),
                                                        )
                                                        .clicked()
                                                    {
                                                        kill_pid = Some((p.pid, p.name.clone()));
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(4.0);
                            }
                        });
                    if let Some((pid, pname)) = kill_pid {
                        self.send_machine_cmd(&machine_id, "kill_process", "", pid, "", "");
                        self.show_toast(format!("Đã đóng ứng dụng {} (PID {})", pname, pid), false);
                        self.send_machine_cmd(&machine_id, "list_processes", "", 0, "", "");
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ui.label(RichText::new("Mở trang web / Ứng dụng từ xa").strong());
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.remote_url_input)
                                .hint_text("https://... hoặc notepad.exe")
                                .desired_width(210.0),
                        );
                        if ui.button("Mở").clicked() && !self.remote_url_input.trim().is_empty() {
                            let u = self.remote_url_input.trim().to_string();
                            self.send_machine_cmd(&machine_id, "open_url", "", 0, &u, "");
                            self.remote_url_input.clear();
                            self.show_toast("Đã gửi lệnh mở từ xa", false);
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("📤 Chuyển dữ liệu & Cài phần mềm").strong());
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.push_file_path)
                                .hint_text("Đường dẫn tệp trên máy Admin...")
                                .desired_width(200.0),
                        );
                        if ui.button("Chọn tệp").clicked() {
                            if let Some(p) = pick_local_file_dialog() {
                                self.push_file_path = p;
                            }
                        }
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.push_dest_dir)
                            .hint_text("Thư mục lưu trên máy SV")
                            .desired_width(f32::INFINITY),
                    );
                    ui.checkbox(&mut self.push_run_after, "Tự chạy cài đặt (.exe/.msi/.bat) sau khi gửi");
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Gửi tệp xuống máy này").color(Color32::WHITE))
                                .fill(Color32::from_rgb(79, 70, 229)),
                        )
                        .clicked()
                    {
                        self.trigger_push_file(vec![machine_id.clone()]);
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.winget_pkg_input)
                                .hint_text("Mã Winget (VD: Google.Chrome)")
                                .desired_width(185.0),
                        );
                        if ui.button("Cài Winget").clicked() && !self.winget_pkg_input.trim().is_empty() {
                            let pkg = self.winget_pkg_input.trim().to_string();
                            self.send_machine_cmd(&machine_id, "install_winget", "", 0, &pkg, "");
                            self.winget_pkg_input.clear();
                            self.show_toast(format!("Đang cài {} qua Winget!", pkg), false);
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Nguồn điện máy nhánh").strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("🔄 Khởi động lại").clicked() {
                            self.send_machine_cmd(&machine_id, "restart", "", 0, "", "");
                            self.show_toast("Đã gửi lệnh khởi động lại sau 10s", false);
                        }
                        if ui.button("⏻ Tắt máy").clicked() {
                            self.send_machine_cmd(&machine_id, "shutdown", "", 0, "", "");
                            self.show_toast("Đã gửi lệnh tắt máy sau 15s", false);
                        }
                        if ui.button("🛑 Hủy tắt").clicked() {
                            self.send_machine_cmd(&machine_id, "cancel_shutdown", "", 0, "", "");
                            self.show_toast("Đã hủy lệnh tắt máy", false);
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Gửi phím tắt nhanh").strong());
                    ui.horizontal_wrapped(|ui| {
                        for (lbl, code) in [
                            ("Alt + F4", "alt_f4"),
                            ("Win + D", "win_d"),
                            ("Ctrl + W", "ctrl_w"),
                            ("Alt + Tab", "alt_tab"),
                        ] {
                            if ui.button(lbl).clicked() {
                                self.send_machine_cmd(&machine_id, "shortcut", "", 0, "", code);
                                self.show_toast(format!("Đã gửi {}", lbl), false);
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Phân phòng máy").strong());
                    let mut chosen_room = current_room_id.clone();
                    let cur_name = rooms
                        .iter()
                        .find(|r| r.id == chosen_room)
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| chosen_room.clone());
                    egui::ComboBox::from_id_salt("modal_room_combo")
                        .selected_text(cur_name)
                        .width(265.0)
                        .show_ui(ui, |ui| {
                            for r in &rooms {
                                ui.selectable_value(&mut chosen_room, r.id.clone(), &r.name);
                            }
                        });
                    if chosen_room != current_room_id {
                        {
                            let mut st = self.state.lock().unwrap();
                            if let Some(m) = st.db.machines.get_mut(&machine_id) {
                                m.room_id = chosen_room.clone();
                            }
                            st.save_db();
                        }
                        self.show_toast("Đã chuyển phòng máy cho thiết bị", false);
                    }
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::from_rgb(2, 6, 23)))
            .show(ctx, |ui| {
                let avail = ui.available_size();
                if let Some((_, tex)) = self.textures.get(&machine_id) {
                    let tex_size = tex.size_vec2();
                    let scale = (avail.x / tex_size.x).min(avail.y / tex_size.y).min(1.0);
                    let draw_size = tex_size * scale;

                    ui.centered_and_justified(|ui| {
                        let (rect, resp) =
                            ui.allocate_exact_size(draw_size, egui::Sense::click_and_drag());
                        ui.painter().image(
                            tex.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );

                        if self.remote_control_enabled {
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::ZERO,
                                Stroke::new(3.0_f32, Color32::from_rgb(239, 68, 68)),
                                egui::StrokeKind::Inside,
                            );

                            if let Some(pos) = resp.hover_pos() {
                                let nx = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0)
                                    as f64;
                                let ny = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0)
                                    as f64;

                                if self.last_mouse_move.elapsed() >= Duration::from_millis(40) {
                                    self.last_mouse_move = Instant::now();
                                    let st = self.state.lock().unwrap();
                                    st.send_to_agent(
                                        &machine_id,
                                        ServerToAgentMsg::Mouse {
                                            action: "move".to_string(),
                                            x: nx,
                                            y: ny,
                                            button: 0,
                                            delta: 0,
                                        },
                                    );
                                }

                                ui.input(|i| {
                                    let st = self.state.lock().unwrap();
                                    for (btn, code) in [
                                        (egui::PointerButton::Primary, 0),
                                        (egui::PointerButton::Middle, 1),
                                        (egui::PointerButton::Secondary, 2),
                                    ] {
                                        if i.pointer.button_pressed(btn) {
                                            st.send_to_agent(
                                                &machine_id,
                                                ServerToAgentMsg::Mouse {
                                                    action: "down".to_string(),
                                                    x: nx,
                                                    y: ny,
                                                    button: code,
                                                    delta: 0,
                                                },
                                            );
                                        }
                                        if i.pointer.button_released(btn) {
                                            st.send_to_agent(
                                                &machine_id,
                                                ServerToAgentMsg::Mouse {
                                                    action: "up".to_string(),
                                                    x: nx,
                                                    y: ny,
                                                    button: code,
                                                    delta: 0,
                                                },
                                            );
                                        }
                                    }
                                    if i.smooth_scroll_delta.y.abs() > 1.0 {
                                        st.send_to_agent(
                                            &machine_id,
                                            ServerToAgentMsg::Mouse {
                                                action: "wheel".to_string(),
                                                x: nx,
                                                y: ny,
                                                button: 0,
                                                delta: if i.smooth_scroll_delta.y > 0.0 {
                                                    120
                                                } else {
                                                    -120
                                                },
                                            },
                                        );
                                    }
                                });
                            }

                            let mut key_msgs = Vec::new();
                            ui.input(|i| {
                                for ev in &i.events {
                                    if let egui::Event::Key {
                                        key,
                                        pressed: true,
                                        modifiers,
                                        ..
                                    } = ev
                                    {
                                        if let Some(vk) = egui_key_to_vk(*key) {
                                            key_msgs.push(ServerToAgentMsg::Key {
                                                action: "press".to_string(),
                                                key_code: vk,
                                                ctrl: modifiers.ctrl,
                                                alt: modifiers.alt,
                                                shift: modifiers.shift,
                                            });
                                        }
                                    }
                                }
                            });
                            if !key_msgs.is_empty() {
                                let st = self.state.lock().unwrap();
                                for km in key_msgs {
                                    st.send_to_agent(&machine_id, km);
                                }
                            }
                        }
                    });
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("Đang tải luồng hình ảnh trực tiếp từ máy nhánh...")
                                .size(15.0)
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    });
                }
            });
    }

    fn render_scanner(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Dò mạng LAN & Phát hiện thiết bị").size(22.0).strong());
        ui.label(
            RichText::new("Quét song song 254 IP trên một lớp mạng /24 để phát hiện máy Windows, cổng mở và địa chỉ MAC")
                .size(12.5)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(12.0);

        let (scanning, status, results, target_room_id) = {
            let st = self.state.lock().unwrap();
            let room_id = if self.selected_room == "all" {
                st.db.rooms[0].id.clone()
            } else {
                self.selected_room.clone()
            };
            (
                st.scan_in_progress,
                st.scan_status.clone(),
                st.scan_results.clone(),
                room_id,
            )
        };

        ui.horizontal(|ui| {
            ui.label("Lớp mạng /24:");
            ui.add(
                egui::TextEdit::singleline(&mut self.scan_subnet_input)
                    .desired_width(150.0)
                    .hint_text("10.0.0"),
            );
            ui.add_enabled_ui(!scanning, |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if scanning {
                                "Đang quét..."
                            } else {
                                "Quét mạng LAN ngay"
                            })
                            .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(37, 99, 235)),
                    )
                    .clicked()
                {
                    scanner::start_lan_scan(self.state.clone(), self.scan_subnet_input.clone());
                }
            });
            if ui.button("10.0.0.0/24").clicked() {
                self.scan_subnet_input = "10.0.0".to_string();
            }
            if ui.button("192.168.10.0/24").clicked() {
                self.scan_subnet_input = "192.168.10".to_string();
            }
        });

        if !status.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(&status).color(Color32::from_rgb(96, 165, 250)));
        }

        ui.add_space(10.0);
        let mut add_host: Option<(String, String, String, String)> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("scanner_table")
                .striped(true)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("IP").strong());
                    ui.label(RichText::new("Tên tạm").strong());
                    ui.label(RichText::new("MAC").strong());
                    ui.label(RichText::new("Cổng đang mở").strong());
                    ui.label(RichText::new("Phân loại").strong());
                    ui.label(RichText::new("Thao tác").strong());
                    ui.end_row();

                    for h in &results {
                        ui.label(RichText::new(&h.ip).monospace());
                        ui.label(&h.name);
                        ui.label(RichText::new(&h.mac).monospace());
                        let ports_str = h
                            .ports
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        ui.label(&ports_str);
                        if h.is_windows_likely {
                            ui.label(
                                RichText::new("Máy Windows")
                                    .strong()
                                    .color(Color32::from_rgb(96, 165, 250)),
                            );
                        } else {
                            ui.label(
                                RichText::new("Hạ tầng / Khác")
                                    .color(Color32::from_rgb(148, 163, 184)),
                            );
                        }
                        if ui.small_button("+ Thêm vào phòng").clicked() {
                            add_host = Some((
                                h.ip.clone(),
                                h.name.clone(),
                                h.mac.clone(),
                                format!("Cổng mở: {}", ports_str),
                            ));
                        }
                        ui.end_row();
                    }
                });
        });

        if let Some((ip, name, mac, note)) = add_host {
            {
                let mut st = self.state.lock().unwrap();
                st.db.machines.insert(
                    ip.clone(),
                    MachineRecord {
                        id: ip.clone(),
                        name: name.clone(),
                        ip,
                        mac,
                        room_id: target_room_id,
                        os_user: String::new(),
                        note,
                        last_seen: None,
                        seat: 0,
                    },
                );
                st.save_db();
            }
            self.show_toast(format!("Đã thêm {} vào bảng kiểm soát", name), false);
        }
    }

    fn render_deploy(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Triển khai Agent cho máy nhánh (Không cần quyền Admin)")
                .size(22.0)
                .strong(),
        );
        ui.label(
            RichText::new("Tạo bộ cài USB hoặc sao chép 1 dòng lệnh cài trực tiếp qua mạng LAN cho từng phòng máy")
                .size(12.5)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(14.0);

        let (rooms, one_liner, ws_url, token, has_exe) = {
            let st = self.state.lock().unwrap();
            (
                st.db.rooms.clone(),
                st.lan_one_liner(&self.deploy_room_id),
                format!("ws://{}:{}/ws/agent", st.server_ip, st.config.port),
                st.config.agent_token.clone(),
                st.find_agent_exe().is_some(),
            )
        };

        egui::Frame::new()
            .fill(Color32::from_rgb(17, 24, 39))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(18))
            .show(ui, |ui| {
                ui.label(RichText::new("1. Chọn phòng máy mục tiêu").strong().size(15.0));
                ui.add_space(6.0);
                let sel_name = rooms
                    .iter()
                    .find(|r| r.id == self.deploy_room_id)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| self.deploy_room_id.clone());

                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("deploy_room_combo")
                        .selected_text(sel_name)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            for r in &rooms {
                                ui.selectable_value(&mut self.deploy_room_id, r.id.clone(), &r.name);
                            }
                        });

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Đóng gói bộ cài USB (client_package)")
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(37, 99, 235)),
                        )
                        .clicked()
                    {
                        let res = {
                            let mut st = self.state.lock().unwrap();
                            st.build_client_package(&self.deploy_room_id)
                        };
                        match res {
                            Ok(dir) => {
                                self.deploy_status =
                                    format!("Đã đóng gói thành công vào: {}", dir.display());
                                self.show_toast("Đã xuất bộ cài máy nhánh!", false);
                            }
                            Err(e) => {
                                self.deploy_status = format!("Lỗi: {}", e);
                                self.show_toast(e, true);
                            }
                        }
                    }
                });

                if !self.deploy_status.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&self.deploy_status)
                            .color(Color32::from_rgb(74, 222, 128)),
                    );
                }

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(10.0);

                ui.label(
                    RichText::new("2. Cài nhanh 1 dòng lệnh qua mạng LAN (Không cần USB, Không cần Admin)")
                        .strong()
                        .size(15.0),
                );
                ui.label(
                    RichText::new("Trên máy nhánh Windows 10/11, bấm Win + R -> dán dòng sau -> Enter:")
                        .size(12.5)
                        .color(Color32::from_rgb(148, 163, 184)),
                );
                ui.add_space(6.0);

                let mut cmd_display = one_liner.clone();
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut cmd_display)
                            .font(egui::TextStyle::Monospace)
                            .desired_width((ui.available_width() - 120.0).max(200.0)),
                    );
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Sao chép lệnh").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74)),
                        )
                        .clicked()
                    {
                        ctx.copy_text(one_liner);
                        self.show_toast("Đã sao chép lệnh cài đặt 1 dòng!", false);
                    }
                });

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(8.0);
                ui.label(format!("Địa chỉ WebSocket máy chủ: {}", ws_url));
                ui.label(format!("Mã xác thực Agent Token: {}", token));
                ui.label(format!(
                    "Trạng thái file LabAgent.exe (Rust): {}",
                    if has_exe { "Sẵn sàng" } else { "Chưa tìm thấy cạnh file exe" }
                ));
            });
    }

    fn render_audit(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Nhật ký kết nối & Can thiệp").size(22.0).strong());
        ui.add_space(10.0);
        let logs = {
            let st = self.state.lock().unwrap();
            st.db.audit_logs.clone()
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("audit_grid")
                .striped(true)
                .spacing([18.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Thời gian").strong());
                    ui.label(RichText::new("Hành động").strong());
                    ui.label(RichText::new("Đối tượng").strong());
                    ui.label(RichText::new("Chi tiết").strong());
                    ui.end_row();
                    for l in &logs {
                        ui.label(RichText::new(&l.time).monospace().size(12.0));
                        ui.label(
                            RichText::new(&l.action)
                                .strong()
                                .color(Color32::from_rgb(96, 165, 250)),
                        );
                        ui.label(&l.target);
                        ui.label(&l.detail);
                        ui.end_row();
                    }
                });
        });
    }

    fn render_security(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Cài đặt bảo mật Máy Chủ & Android").size(22.0).strong());
        ui.add_space(12.0);

        let (token, mobile_pin) = {
            let st = self.state.lock().unwrap();
            (st.config.agent_token.clone(), st.config.mobile_pin.clone())
        };

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(17, 24, 39))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(18))
                .show(ui, |ui| {
                    ui.set_max_width(540.0);
                    ui.label(RichText::new("1. Đổi mật khẩu đăng nhập Admin (Windows 10)").strong().size(15.0));
                    ui.add_space(6.0);
                    ui.label("Mật khẩu hiện tại:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cur_pass_input)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Mật khẩu mới (tối thiểu 6 ký tự):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_pass_input)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Cập nhật mật khẩu Admin").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(37, 99, 235)),
                        )
                        .clicked()
                    {
                        let res = {
                            let mut st = self.state.lock().unwrap();
                            st.change_password(&self.cur_pass_input, &self.new_pass_input)
                        };
                        match res {
                            Ok(()) => {
                                self.cur_pass_input.clear();
                                self.new_pass_input.clear();
                                self.pass_status = "Đã cập nhật mật khẩu Admin thành công!".to_string();
                                self.show_toast("Đã đổi mật khẩu Admin", false);
                            }
                            Err(e) => self.pass_status = e,
                        }
                    }

                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(10.0);

                    ui.label(
                        RichText::new(format!("2. Mã PIN kết nối Android S25 Ultra (Hiện tại: {})", mobile_pin))
                            .strong()
                            .size(15.0),
                    );
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cur_pin_input)
                            .password(true)
                            .hint_text("Mã PIN hiện tại")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_pin_input)
                            .password(true)
                            .hint_text("Mã PIN mới (tối thiểu 6 ký tự)")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Đổi Mã PIN Android").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(2, 132, 199)),
                        )
                        .clicked()
                    {
                        let res = {
                            let mut st = self.state.lock().unwrap();
                            st.change_mobile_pin(&self.cur_pin_input, &self.new_pin_input)
                        };
                        match res {
                            Ok(_) => {
                                self.cur_pin_input.clear();
                                self.new_pin_input.clear();
                                self.pass_status = "Đã cập nhật mã PIN Android mới!".to_string();
                                self.show_toast("Đã đổi mã PIN Android", false);
                            }
                            Err(e) => self.pass_status = e,
                        }
                    }

                    if !self.pass_status.is_empty() {
                        ui.add_space(6.0);
                        ui.label(RichText::new(&self.pass_status).color(Color32::from_rgb(96, 165, 250)));
                    }

                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.label(RichText::new("3. Mã xác thực máy nhánh (Agent Token)").strong().size(15.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&token)
                                .monospace()
                                .color(Color32::from_rgb(134, 239, 172)),
                        );
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Tạo mã mới").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(220, 38, 38)),
                            )
                            .clicked()
                        {
                            {
                                let mut st = self.state.lock().unwrap();
                                st.rotate_token();
                            }
                            self.show_toast("Đã xoay vòng Agent Token mới!", false);
                        }
                    });
                });
        });
    }

    fn render_popups(&mut self, ctx: &egui::Context) {
        if self.show_add_room {
            egui::Window::new("Thêm phòng máy mới")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.label("Tên phòng máy:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_room_name)
                            .hint_text("VD: Phòng Máy 04 - Tầng 2")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Dải mạng LAN / VLAN:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_room_subnet)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Ghi chú:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_room_desc)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Hủy").clicked() {
                            self.show_add_room = false;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Tạo phòng máy").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .clicked()
                            && !self.new_room_name.trim().is_empty()
                        {
                            let created_name = {
                                let mut st = self.state.lock().unwrap();
                                let r = Room {
                                    id: format!("room-{}", random_hex(3)),
                                    name: self.new_room_name.trim().to_string(),
                                    subnet: self.new_room_subnet.trim().to_string(),
                                    description: self.new_room_desc.trim().to_string(),
                                    seats: 40,
                                };
                                let n = r.name.clone();
                                st.db.rooms.push(r);
                                st.add_audit("PHÒNG MÁY", &n, "Tạo phòng máy mới");
                                n
                            };
                            self.new_room_name.clear();
                            self.new_room_desc.clear();
                            self.show_add_room = false;
                            self.show_toast(format!("Đã tạo {}", created_name), false);
                        }
                    });
                });
        }

        if self.show_add_machine {
            let rooms_list = {
                let st = self.state.lock().unwrap();
                st.db.rooms.clone()
            };
            egui::Window::new("Thêm máy mới vào phòng")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_width(370.0);
                    ui.label("Phòng máy:");
                    let cur_r_name = rooms_list
                        .iter()
                        .find(|r| r.id == self.add_m_room_id)
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| self.add_m_room_id.clone());
                    egui::ComboBox::from_id_salt("add_m_room_combo")
                        .selected_text(cur_r_name)
                        .width(350.0)
                        .show_ui(ui, |ui| {
                            for r in &rooms_list {
                                ui.selectable_value(&mut self.add_m_room_id, r.id.clone(), &r.name);
                            }
                        });
                    ui.add_space(6.0);
                    ui.label("Tên máy (VD: SV-08):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_m_name)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Địa chỉ IP (VD: 10.0.0.108):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_m_ip)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Địa chỉ MAC (cho Wake-on-LAN, tùy chọn):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_m_mac)
                            .hint_text("AA:BB:CC:DD:EE:FF")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Vị trí chỗ ngồi (1..40, bỏ trống sẽ tự chọn):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_m_seat_str)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label("Ghi chú:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_m_note)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Hủy").clicked() {
                            self.show_add_machine = false;
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Lưu máy mới").color(Color32::WHITE))
                                    .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .clicked()
                        {
                            let seat = self.add_m_seat_str.trim().parse::<u32>().unwrap_or(0);
                            let res = {
                                let mut st = self.state.lock().unwrap();
                                st.add_or_update_machine(
                                    &self.add_m_room_id,
                                    &self.add_m_name,
                                    &self.add_m_ip,
                                    &self.add_m_mac,
                                    seat,
                                    &self.add_m_note,
                                )
                            };
                            match res {
                                Ok(rec) => {
                                    self.add_m_name.clear();
                                    self.add_m_ip.clear();
                                    self.add_m_mac.clear();
                                    self.add_m_seat_str.clear();
                                    self.add_m_note.clear();
                                    self.show_add_machine = false;
                                    self.show_toast(
                                        format!("Đã thêm {} (Vị trí Máy {:02})", rec.name, rec.seat),
                                        false,
                                    );
                                }
                                Err(e) => self.show_toast(e, true),
                            }
                        }
                    });
                });
        }

        if self.show_room_push {
            egui::Window::new("📤 Chuyển dữ liệu & Cài phần mềm cả phòng")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label("1. Chọn tệp hoặc bộ cài (.exe / .msi / .bat / tài liệu) từ máy Admin:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.push_file_path)
                                .desired_width(305.0),
                        );
                        if ui.button("Chọn tệp...").clicked() {
                            if let Some(p) = pick_local_file_dialog() {
                                self.push_file_path = p;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.label("Thư mục đích trên các máy sinh viên:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.push_dest_dir)
                            .desired_width(f32::INFINITY),
                    );
                    ui.checkbox(&mut self.push_run_after, "Tự động chạy cài đặt sau khi truyền xong");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Gửi xuống các máy Online trong phòng")
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(79, 70, 229)),
                            )
                            .clicked()
                        {
                            let targets: Vec<String> = {
                                let st = self.state.lock().unwrap();
                                st.db
                                    .machines
                                    .values()
                                    .filter(|m| self.selected_room == "all" || m.room_id == self.selected_room)
                                    .map(|m| m.id.clone())
                                    .collect()
                            };
                            self.trigger_push_file(targets);
                            self.show_room_push = false;
                        }
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.label("2. Hoặc cài phần mềm tự động qua Winget cho cả phòng:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.winget_pkg_input)
                                .hint_text("VD: Google.Chrome, 7zip.7zip, VideoLAN.VLC")
                                .desired_width(290.0),
                        );
                        if ui.button("Cài cả phòng").clicked() && !self.winget_pkg_input.trim().is_empty() {
                            let pkg = self.winget_pkg_input.trim().to_string();
                            let msg = {
                                let mut st = self.state.lock().unwrap();
                                st.dispatch_room_command(&self.selected_room, "install_winget", "", &pkg)
                            };
                            match msg {
                                Ok(m) => self.show_toast(m, false),
                                Err(e) => self.show_toast(e, true),
                            }
                            self.winget_pkg_input.clear();
                            self.show_room_push = false;
                        }
                    });

                    ui.add_space(10.0);
                    if ui.button("Đóng").clicked() {
                        self.show_room_push = false;
                    }
                });
        }

        let mut confirm_dialog = false;
        let mut cancel_dialog = false;
        if let Some(dlg) = &mut self.alert_dialog {
            egui::Window::new(&dlg.title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(if dlg.is_lock_dialog {
                        "Thông điệp hiển thị trên màn hình khóa:"
                    } else {
                        "Nội dung thông báo gửi tới máy nhánh:"
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut dlg.message)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Hủy").clicked() {
                            cancel_dialog = true;
                        }
                        let ok_lbl = if dlg.is_lock_dialog {
                            "Xác nhận Khóa"
                        } else {
                            "Gửi thông báo"
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(ok_lbl).color(Color32::WHITE))
                                    .fill(Color32::from_rgb(37, 99, 235)),
                            )
                            .clicked()
                        {
                            confirm_dialog = true;
                        }
                    });
                });
        }
        if cancel_dialog {
            self.alert_dialog = None;
        } else if confirm_dialog {
            if let Some(dlg) = self.alert_dialog.take() {
                let action = if dlg.is_lock_dialog { "lock" } else { "alert" };
                if let Some(target_id) = dlg.target_id {
                    self.send_machine_cmd(&target_id, action, &dlg.message, 0, "", "");
                    self.show_toast("Đã gửi lệnh tới máy nhánh!", false);
                } else {
                    let count = self.broadcast_room_action(action, &dlg.message);
                    self.show_toast(
                        format!("Đã gửi lệnh '{}' tới {} máy trực tuyến", action, count),
                        false,
                    );
                }
            }
        }

        if let Some((msg, at, is_err)) = &self.toast_msg {
            if at.elapsed() < Duration::from_secs(4) {
                egui::Area::new(egui::Id::new("toast_area"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
                    .show(ctx, |ui| {
                        let col = if *is_err {
                            Color32::from_rgb(220, 38, 38)
                        } else {
                            Color32::from_rgb(22, 163, 74)
                        };
                        egui::Frame::new()
                            .fill(Color32::from_rgb(30, 41, 59))
                            .stroke(Stroke::new(1.5_f32, col))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.label(RichText::new(msg).color(Color32::WHITE).size(13.0));
                            });
                    });
            } else {
                self.toast_msg = None;
            }
        }
    }

    fn send_machine_cmd(
        &self,
        machine_id: &str,
        action: &str,
        message: &str,
        pid: u32,
        url: &str,
        shortcut: &str,
    ) {
        let mut st = self.state.lock().unwrap();
        let _ = st.dispatch_command_to_target(machine_id, action, message, pid, url, shortcut);
    }

    fn trigger_push_file(&mut self, targets: Vec<String>) {
        let path = std::path::PathBuf::from(self.push_file_path.trim().trim_matches('"'));
        if !path.is_file() {
            self.show_toast("Đường dẫn tệp trên máy Admin không tồn tại!", true);
            return;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            self.show_toast("Không đọc được tệp đã chọn!", true);
            return;
        };
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file.bin")
            .to_string();
        let res = {
            let mut st = self.state.lock().unwrap();
            st.push_file_to_targets(
                targets,
                &fname,
                bytes,
                &self.push_dest_dir,
                self.push_run_after,
                &self.push_run_args,
            )
        };
        match res {
            Ok(msg) => self.show_toast(msg, false),
            Err(e) => self.show_toast(e, true),
        }
    }

    fn broadcast_room_action(&self, action: &str, message: &str) -> usize {
        let mut st = self.state.lock().unwrap();
        let target_ids: Vec<String> = st
            .db
            .machines
            .values()
            .filter(|m| self.selected_room == "all" || m.room_id == self.selected_room)
            .map(|m| m.id.clone())
            .collect();

        let mut count = 0;
        for id in target_ids {
            if st.send_to_agent(
                &id,
                ServerToAgentMsg::Command {
                    action: action.to_string(),
                    message: message.to_string(),
                    pid: 0,
                    url: String::new(),
                    shortcut: String::new(),
                },
            ) {
                count += 1;
                if action == "lock" || action == "unlock" {
                    if let Some(a) = st.live_agents.get_mut(&id) {
                        a.locked = action == "lock";
                    }
                }
            }
        }
        st.add_audit(
            "LỆNH CẢ PHÒNG",
            &self.selected_room,
            &format!("{} -> {} máy", action, count),
        );
        count
    }
    fn render_accounts_notes(&mut self, ui: &mut egui::Ui) {
        ui.heading(
            RichText::new("📒 Tài khoản Nội bộ, Nhật ký Admin & Ghi chú Bảo trì Máy")
                .size(21.0)
                .strong()
                .color(Color32::WHITE),
        );
        ui.label(
            RichText::new("Tài khoản lưu tại data/accounts/ | Nhật ký hoạt động tại data/admin_notes/accounts/ | Ghi chú máy tại data/admin_notes/machines/")
                .size(12.0)
                .color(Color32::from_rgb(148, 163, 184)),
        );
        ui.add_space(10.0);

        let (accounts, activities, mut machine_list, all_notes) = {
            let st = self.state.lock().unwrap();
            let mut mlist: Vec<(String, String)> = vec![(
                state::HOST_PC_ID.to_string(),
                format!("{} (Máy chủ Hub)", st.host_name),
            )];
            for m in st.db.machines.values() {
                mlist.push((m.id.clone(), m.name.clone()));
            }
            let mut notes = Vec::new();
            for list in st.machine_notes.values() {
                notes.extend(list.clone());
            }
            (
                st.accounts.clone(),
                st.account_activities.clone(),
                mlist,
                notes,
            )
        };
        machine_list.sort_by(|a, b| a.1.cmp(&b.1));

        ui.columns(2, |cols| {
            cols[0].group(|ui| {
                ui.label(RichText::new("👤 Danh sách Tài khoản Nội bộ").strong().color(Color32::WHITE));
                if ui.button("Xem nhật ký tất cả tài khoản").clicked() {
                    self.selected_account_filter.clear();
                }
                egui::ScrollArea::vertical().id_salt("acc_list").max_height(160.0).show(ui, |ui| {
                    if accounts.is_empty() {
                        ui.label(RichText::new("Chưa có tài khoản nào tự đăng ký.").color(Color32::GRAY));
                    }
                    for acc in &accounts {
                        let label = format!("{} (@{}) • SĐT: {}", acc.full_name, acc.username, acc.phone);
                        if ui.selectable_label(self.selected_account_filter == acc.username, label).clicked() {
                            self.selected_account_filter = acc.username.clone();
                        }
                    }
                });

                ui.separator();
                let title = if self.selected_account_filter.is_empty() {
                    "🕒 Nhật ký hoạt động (Tất cả)".to_string()
                } else {
                    format!("🕒 Nhật ký hoạt động (@{})", self.selected_account_filter)
                };
                ui.label(RichText::new(title).strong().color(Color32::from_rgb(56, 189, 248)));
                egui::ScrollArea::vertical().id_salt("acc_logs").max_height(260.0).show(ui, |ui| {
                    for log in activities
                        .iter()
                        .filter(|e| self.selected_account_filter.is_empty() || e.username == self.selected_account_filter)
                        .take(100)
                    {
                        ui.label(
                            RichText::new(format!(
                                "[{}] @{} ({}) • {} -> {}: {}",
                                log.time, log.username, log.full_name, log.action, log.target, log.detail
                            ))
                            .size(11.5)
                            .color(Color32::from_rgb(203, 213, 225)),
                        );
                    }
                });
            });

            cols[1].group(|ui| {
                ui.label(RichText::new("🔧 Thêm Ghi chú Bảo trì / Thay thế Linh kiện").strong().color(Color32::WHITE));
                egui::ComboBox::from_label("Chọn máy")
                    .selected_text(
                        machine_list
                            .iter()
                            .find(|(id, _)| id == &self.note_machine_id)
                            .map(|(_, n)| n.as_str())
                            .unwrap_or(&self.note_machine_id),
                    )
                    .show_ui(ui, |ui| {
                        for (id, name) in &machine_list {
                            ui.selectable_value(&mut self.note_machine_id, id.clone(), name);
                        }
                    });
                egui::ComboBox::from_label("Tình trạng")
                    .selected_text(&self.note_status_input)
                    .show_ui(ui, |ui| {
                        for st_opt in ["Bình thường", "Cần kiểm tra", "Đang bảo trì", "Cần thay linh kiện"] {
                            ui.selectable_value(&mut self.note_status_input, st_opt.to_string(), st_opt);
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label("Thông tin máy:");
                    ui.text_edit_singleline(&mut self.note_info_input);
                });
                ui.horizontal(|ui| {
                    ui.label("Mốc lịch bảo trì:");
                    ui.text_edit_singleline(&mut self.note_date_input);
                });
                ui.label("Chi tiết bảo trì / linh kiện:");
                ui.text_edit_multiline(&mut self.note_parts_input);
                if ui.button("💾 Lưu ghi chú máy").clicked() {
                    if self.note_info_input.trim().is_empty() && self.note_parts_input.trim().is_empty() {
                        self.show_toast("Vui lòng nhập thông tin hoặc ghi chú linh kiện!", true);
                    } else {
                        {
                            let mut st = self.state.lock().unwrap();
                            let admin_u = st.config.admin_username.clone();
                            st.upsert_machine_note(
                                &self.note_machine_id,
                                None,
                                &self.note_info_input,
                                &self.note_status_input,
                                &self.note_date_input,
                                &self.note_parts_input,
                                &admin_u,
                                "Quản trị viên",
                            );
                        }
                        self.note_info_input.clear();
                        self.note_date_input.clear();
                        self.note_parts_input.clear();
                        self.show_toast("Đã lưu ghi chú bảo trì máy!", false);
                    }
                }

                ui.separator();
                ui.label(RichText::new("📋 Danh sách Ghi chú Bảo trì Các Máy").strong().color(Color32::from_rgb(250, 204, 21)));
                egui::ScrollArea::vertical().id_salt("machine_notes_scroll").max_height(220.0).show(ui, |ui| {
                    if all_notes.is_empty() {
                        ui.label(RichText::new("Chưa có ghi chú bảo trì nào.").color(Color32::GRAY));
                    }
                    for n in &all_notes {
                        ui.label(
                            RichText::new(format!(
                                "• {} | {} | Lịch: {} | {} | {} ({})",
                                n.machine_name, n.status, n.scheduled_date, n.info, n.parts_note, n.updated_at
                            ))
                            .size(11.5)
                            .color(Color32::from_rgb(226, 232, 240)),
                        );
                    }
                });
            });
        });
    }
}

impl eframe::App for LabAdminApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_textures(ctx);
        ctx.request_repaint_after(Duration::from_millis(80));

        if !self.logged_in {
            self.render_login(ctx);
            return;
        }

        if self.control_machine_id.is_some() {
            self.render_control_view(ctx);
            self.render_popups(ctx);
            return;
        }

        self.render_sidebar(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(11, 17, 32))
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ctx, |ui| match self.active_tab {
                ActiveTab::Dashboard => self.render_dashboard(ui),
                ActiveTab::Mobile => self.render_mobile_tab(ctx, ui),
                ActiveTab::Scanner => self.render_scanner(ui),
                ActiveTab::Deploy => self.render_deploy(ctx, ui),
                ActiveTab::Audit => self.render_audit(ui),
                ActiveTab::AccountsNotes => self.render_accounts_notes(ui),
                ActiveTab::Security => self.render_security(ui),
            });

        self.render_popups(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        tunnel::stop_tunnel();
    }
}

fn pick_local_file_dialog() -> Option<String> {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let script = "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.OpenFileDialog; if($f.ShowDialog() -eq 'OK'){ $f.FileName }";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn nav_button(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let fill = if active {
        Color32::from_rgba_unmultiplied(59, 130, 246, 52)
    } else {
        Color32::TRANSPARENT
    };
    let text_col = if active {
        Color32::from_rgb(147, 197, 253)
    } else {
        Color32::from_rgb(203, 213, 225)
    };
    ui.add_sized(
        [ui.available_width(), 32.0],
        egui::Button::new(RichText::new(label).color(text_col).size(13.0))
            .fill(fill)
            .stroke(Stroke::NONE),
    )
    .clicked()
}

fn kpi_card(ui: &mut egui::Ui, label: &str, value: &str, value_col: Color32) {
    egui::Frame::new()
        .fill(Color32::from_rgb(17, 24, 39))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(label)
                    .size(11.5)
                    .color(Color32::from_rgb(148, 163, 184)),
            );
            ui.label(RichText::new(value).size(24.0).strong().color(value_col));
        });
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn setup_vietnamese_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_vn".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "win_vn".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("win_vn".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn configure_dark_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::from_rgb(17, 24, 39);
    visuals.panel_fill = Color32::from_rgb(11, 17, 32);
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(17, 24, 39);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 59);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(51, 65, 85);
    visuals.widgets.active.bg_fill = Color32::from_rgb(37, 99, 235);
    ctx.set_visuals(visuals);
}

fn egui_key_to_vk(key: egui::Key) -> Option<u16> {
    use egui::Key;
    Some(match key {
        Key::Enter => 0x0D,
        Key::Tab => 0x09,
        Key::Backspace => 0x08,
        Key::Escape => 0x1B,
        Key::Space => 0x20,
        Key::Delete => 0x2E,
        Key::Insert => 0x2D,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::A => 0x41, Key::B => 0x42, Key::C => 0x43, Key::D => 0x44, Key::E => 0x45,
        Key::F => 0x46, Key::G => 0x47, Key::H => 0x48, Key::I => 0x49, Key::J => 0x4A,
        Key::K => 0x4B, Key::L => 0x4C, Key::M => 0x4D, Key::N => 0x4E, Key::O => 0x4F,
        Key::P => 0x50, Key::Q => 0x51, Key::R => 0x52, Key::S => 0x53, Key::T => 0x54,
        Key::U => 0x55, Key::V => 0x56, Key::W => 0x57, Key::X => 0x58, Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::Num0 => 0x30, Key::Num1 => 0x31, Key::Num2 => 0x32, Key::Num3 => 0x33,
        Key::Num4 => 0x34, Key::Num5 => 0x35, Key::Num6 => 0x36, Key::Num7 => 0x37,
        Key::Num8 => 0x38, Key::Num9 => 0x39,
        Key::F1 => 0x70, Key::F2 => 0x71, Key::F3 => 0x72, Key::F4 => 0x73,
        Key::F5 => 0x74, Key::F6 => 0x75, Key::F7 => 0x76, Key::F8 => 0x77,
        Key::F9 => 0x78, Key::F10 => 0x79, Key::F11 => 0x7A, Key::F12 => 0x7B,
        Key::Minus => 0xBD,
        Key::Plus | Key::Equals => 0xBB,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Semicolon => 0xBA,
        _ => return None,
    })
}

fn takeover_previous_instance() {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let my_pid = std::process::id();
    let filter = format!("PID ne {}", my_pid);
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "LabRemoteServer.exe", "/FI", &filter])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "cloudflared.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    thread::sleep(Duration::from_millis(250));
}

fn main() -> eframe::Result<()> {
    std::panic::set_hook(Box::new(|info| {
        let log_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("crash_panic.log")))
            .unwrap_or_else(|| std::path::PathBuf::from("crash_panic.log"));
        let _ = std::fs::write(log_path, format!("PANIC: {}", info));
    }));
    takeover_previous_instance();
    let args: Vec<String> = std::env::args().collect();
    let headless = args.iter().any(|a| a == "--headless");
    let use_tunnel = args.iter().any(|a| a == "--tunnel");

    let state: SharedState = Arc::new(Mutex::new(AppState::load_or_init()));
    server::start_embedded_server(state.clone());
    start_host_telemetry_thread(state.clone());

    let (lan_url, auto_tunnel) = {
        let st = state.lock().unwrap();
        (
            format!("http://{}:{}", st.server_ip, st.config.port),
            st.config.auto_tunnel,
        )
    };
    tunnel::update_qr_and_tunnel_info(&state, &lan_url, false);
    if use_tunnel || auto_tunnel {
        tunnel::start_tunnel(state.clone());
    }

    if headless {
        loop {
            thread::sleep(Duration::from_secs(10));
        }
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust PC Hub — Quản Lý Phòng Máy & S25 Ultra Remote")
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size([960.0, 620.0]),
        ..Default::default()
    };

    let res = eframe::run_native(
        "Rust PC Hub",
        native_options,
        Box::new(move |cc| Ok(Box::new(LabAdminApp::new(cc, state)))),
    );
    tunnel::stop_tunnel();
    if let Err(ref e) = res {
        let log_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("startup_error.log")))
            .unwrap_or_else(|| std::path::PathBuf::from("startup_error.log"));
        let _ = std::fs::write(log_path, format!("eframe error: {:?}", e));
    }
    res
}
