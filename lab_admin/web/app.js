(() => {
  "use strict";

  const TOKEN_KEY = "rust_pc_hub_token";
  const TARGET_KEY = "rust_pc_hub_target";

  let authToken = localStorage.getItem(TOKEN_KEY) || "";
  let targetMachineId = localStorage.getItem(TARGET_KEY) || "HOST-PC";
  let selectedRoomId = "all";
  let roomsCache = [];
  let machinesCache = [];
  let ws = null;
  let reconnectTimer = null;
  let fleetPollTimer = null;
  let activeTab = "tab-screen";

  // Control mode: 'laptop' | 'direct'
  let controlLayout = "laptop";
  let dragLockActive = false;
  let zoom = 1;
  let panX = 0;
  let panY = 0;

  // Live Keyboard State
  const KB_SENTINEL = "  ";
  let kbLiveMode = true;
  let prevKbValue = KB_SENTINEL;
  let kbComposing = false;

  // Metrics
  let frameCount = 0;
  let lastFpsTick = performance.now();
  let lastPingMs = 0;

  // Files
  let currentDirPath = "";
  let parentDirPath = null;
  let deferredInstallPrompt = null;

  // DOM
  const loginOverlay = document.getElementById("login-overlay");
  const appShell = document.getElementById("app-shell");
  const loginForm = document.getElementById("login-form");
  const accessCodeInput = document.getElementById("access-code-input");
  const loginError = document.getElementById("login-error");
  const wsDot = document.getElementById("ws-dot");
  const pcNameLabel = document.getElementById("pc-name-label");
  const fpsLatencyLabel = document.getElementById("fps-latency-label");
  const installPwaBtn = document.getElementById("install-pwa-btn");
  const fullscreenBtn = document.getElementById("fullscreen-btn");

  const tabScreen = document.getElementById("tab-screen");
  const canvas = document.getElementById("screen-canvas");
  const ctx = canvas.getContext("2d", { alpha: false });
  const viewportWrap = document.getElementById("viewport-wrap");
  const qualitySelect = document.getElementById("quality-select");
  const speedSelect = document.getElementById("speed-select");
  const modeLaptopBtn = document.getElementById("mode-laptop-btn");
  const modeDirectBtn = document.getElementById("mode-direct-btn");
  const resetZoomBtn = document.getElementById("reset-zoom-btn");
  const lockBanner = document.getElementById("lock-banner");
  const lockBannerText = document.getElementById("lock-banner-text");

  const touchpadArea = document.getElementById("touchpad-area");
  const touchGlow = document.getElementById("touch-glow");
  const scrollStrip = document.getElementById("touchpad-scroll-strip");
  const hwLeftBtn = document.getElementById("hw-left-btn");
  const hwDoubleBtn = document.getElementById("hw-double-btn");
  const hwDragBtn = document.getElementById("hw-drag-btn");
  const hwRightBtn = document.getElementById("hw-right-btn");

  const toggleKbBtn = document.getElementById("toggle-kb-btn");
  const kbDrawer = document.getElementById("kb-drawer");
  const liveKbArea = document.getElementById("live-kb-area");
  const kbModeLiveBtn = document.getElementById("kb-mode-live");
  const kbModeBatchBtn = document.getElementById("kb-mode-batch");
  const kbBatchSendBtn = document.getElementById("kb-batch-send-btn");
  const kbCloseBtn = document.getElementById("kb-close-btn");

  const toastEl = document.getElementById("toast");
  let toastTimer = null;

  function showToast(msg) {
    toastEl.textContent = msg;
    toastEl.classList.remove("hidden");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toastEl.classList.add("hidden"), 2500);
  }

  function vibrate(ms = 10) {
    if (navigator.vibrate) {
      try {
        navigator.vibrate(ms);
      } catch (_) {}
    }
  }

  async function apiFetch(path, options = {}) {
    const headers = Object.assign({}, options.headers || {});
    if (authToken) {
      headers["Authorization"] = `Bearer ${authToken}`;
    }
    if (options.json !== undefined) {
      headers["Content-Type"] = "application/json";
      options.body = JSON.stringify(options.json);
      delete options.json;
    }
    options.headers = headers;
    const res = await fetch(path, options);
    if (res.status === 401 && path !== "/api/auth/login") {
      handleLogout("Phiên đăng nhập đã hết hạn.");
      throw new Error("Unauthorized");
    }
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(data.detail || `Lỗi máy chủ (${res.status})`);
    }
    return data;
  }

  // ---------- PWA Service Worker & Install ----------
  if ("serviceWorker" in navigator) {
    window.addEventListener("load", () => {
      navigator.serviceWorker.register("/sw.js").catch(() => {});
    });
  }

  window.addEventListener("beforeinstallprompt", (e) => {
    e.preventDefault();
    deferredInstallPrompt = e;
    installPwaBtn.classList.remove("hidden");
  });

  installPwaBtn.addEventListener("click", async () => {
    if (!deferredInstallPrompt) return;
    deferredInstallPrompt.prompt();
    await deferredInstallPrompt.userChoice;
    deferredInstallPrompt = null;
    installPwaBtn.classList.add("hidden");
  });

  fullscreenBtn.addEventListener("click", () => {
    if (!document.fullscreenElement) {
      document.documentElement.requestFullscreen().catch(() => {});
    } else {
      document.exitFullscreen().catch(() => {});
    }
  });

  document.getElementById("pc-switcher-top").addEventListener("click", () => {
    switchTab("tab-fleet");
  });

  // ---------- Authentication ----------
  function updateTopBarTitle() {
    const found = machinesCache.find((m) => m.id === targetMachineId);
    const label = found
      ? found.is_host
        ? `Máy chủ: ${found.name}`
        : `${found.name} (${found.ip})`
      : targetMachineId === "HOST-PC"
      ? "Máy chủ (HOST-PC)"
      : targetMachineId;
    pcNameLabel.textContent = `${label} ▾`;
    document.getElementById("power-target-title").textContent = `⚡ Nguồn điện: ${label}`;
  }

  let currentUser = { username: "admin", full_name: "Quản trị viên", role: "admin" };

  function enterApp(info) {
    currentUser = {
      username: info.username || "admin",
      full_name: info.full_name || info.username || "Quản trị viên",
      role: info.role || "admin",
    };
    const badge = document.getElementById("current-user-badge");
    if (badge) {
      badge.textContent = `${currentUser.full_name} (@${currentUser.username}) • ${currentUser.role === "admin" ? "Quản trị viên (Admin)" : "Tài khoản nội bộ"}`;
    }
    const adminBtn = document.getElementById("btn-open-admin-notes");
    if (adminBtn) {
      adminBtn.classList.toggle("hidden", currentUser.role !== "admin");
    }
    const filesNav = document.querySelector('.nav-item[data-tab="tab-files"]');
    if (filesNav) {
      filesNav.classList.toggle("hidden", currentUser.role !== "admin");
    }
    const changeCodeCard = document.getElementById("change-code-form")?.closest(".card");
    if (changeCodeCard) {
      changeCodeCard.classList.toggle("hidden", currentUser.role !== "admin");
    }
    loginOverlay.classList.add("hidden");
    appShell.classList.remove("hidden");
    updateTopBarTitle();
    connectWebSocket();
    refreshFleetData(false);
  }

  function handleLogout(reason = "") {
    authToken = "";
    localStorage.removeItem(TOKEN_KEY);
    if (ws) {
      ws.onclose = null;
      ws.close();
      ws = null;
    }
    clearTimeout(reconnectTimer);
    clearInterval(fleetPollTimer);
    appShell.classList.add("hidden");
    loginOverlay.classList.remove("hidden");
    loginError.textContent = reason;
  }

  // Auth mode tabs (PIN / Tài khoản / Đăng ký)
  const credLoginForm = document.getElementById("cred-login-form");
  const registerForm = document.getElementById("register-form");
  const authTabPin = document.getElementById("auth-tab-pin");
  const authTabUser = document.getElementById("auth-tab-user");
  const authTabReg = document.getElementById("auth-tab-reg");

  function setAuthMode(mode) {
    loginError.textContent = "";
    loginForm.classList.toggle("hidden", mode !== "pin");
    credLoginForm.classList.toggle("hidden", mode !== "user");
    registerForm.classList.toggle("hidden", mode !== "reg");
    authTabPin.classList.toggle("accent", mode === "pin");
    authTabUser.classList.toggle("accent", mode === "user");
    authTabReg.classList.toggle("accent", mode === "reg");
  }
  authTabPin.addEventListener("click", () => setAuthMode("pin"));
  authTabUser.addEventListener("click", () => setAuthMode("user"));
  authTabReg.addEventListener("click", () => setAuthMode("reg"));

  loginForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    loginError.textContent = "";
    const code = accessCodeInput.value.trim();
    if (!code) return;
    try {
      const data = await apiFetch("/api/auth/login", {
        method: "POST",
        json: { access_code: code },
      });
      authToken = data.token;
      localStorage.setItem(TOKEN_KEY, authToken);
      accessCodeInput.value = "";
      enterApp(data);
    } catch (err) {
      loginError.textContent = err.message;
    }
  });

  credLoginForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    loginError.textContent = "";
    const username = document.getElementById("login-username-input").value.trim();
    const password = document.getElementById("login-password-input").value;
    try {
      const data = await apiFetch("/api/auth/login", {
        method: "POST",
        json: { username, password },
      });
      authToken = data.token;
      localStorage.setItem(TOKEN_KEY, authToken);
      document.getElementById("login-password-input").value = "";
      enterApp(data);
    } catch (err) {
      loginError.textContent = err.message;
    }
  });

  registerForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    loginError.textContent = "";
    const full_name = document.getElementById("reg-fullname-input").value.trim();
    const username = document.getElementById("reg-username-input").value.trim();
    const password = document.getElementById("reg-password-input").value;
    const phone = document.getElementById("reg-phone-input").value.trim();
    try {
      const data = await apiFetch("/api/auth/register", {
        method: "POST",
        json: { full_name, username, password, phone },
      });
      authToken = data.token;
      localStorage.setItem(TOKEN_KEY, authToken);
      registerForm.reset();
      showToast(data.message || "Đăng ký thành công!");
      enterApp(data);
    } catch (err) {
      loginError.textContent = err.message;
    }
  });

  document.getElementById("btn-logout").addEventListener("click", () => {
    handleLogout("Đã đăng xuất khỏi thiết bị này.");
  });

  // ---------- WebSocket Live Screen & Input ----------
  function getQualityProfile() {
    const preset = qualitySelect.value;
    if (preset === "low") return { scale: 0.45, quality: 42, fps: 11 };
    if (preset === "hd") return { scale: 0.9, quality: 78, fps: 22 };
    return { scale: 0.65, quality: 60, fps: 16 };
  }

  function sendWs(payload) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
      return true;
    }
    return false;
  }

  function pushStreamConfig() {
    const prof = getQualityProfile();
    sendWs({
      type: "config",
      scale: prof.scale,
      quality: prof.quality,
      fps: prof.fps,
      paused: activeTab !== "tab-screen",
    });
  }

  function selectTargetMachine(machineId) {
    targetMachineId = machineId;
    localStorage.setItem(TARGET_KEY, machineId);
    updateTopBarTitle();
    lockBanner.classList.add("hidden");
    if (!sendWs({ type: "switch_machine", machine_id: machineId })) {
      connectWebSocket();
    }
    switchTab("tab-screen");
    showToast(`Đang điều khiển: ${pcNameLabel.textContent.replace(" ▾", "")}`);
  }

  function drawRemoteCursor(cx, cy) {
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, 9, 0, Math.PI * 2);
    ctx.fillStyle = "rgba(56, 189, 248, 0.36)";
    ctx.fill();

    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(cx, cy + 17);
    ctx.lineTo(cx + 5, cy + 13);
    ctx.lineTo(cx + 12, cy + 15);
    ctx.closePath();
    ctx.fillStyle = "#ffffff";
    ctx.fill();
    ctx.lineWidth = 2.2;
    ctx.strokeStyle = "#0284c7";
    ctx.stroke();
    ctx.restore();
  }

  function connectWebSocket() {
    if (!authToken) return;
    if (ws) {
      ws.onclose = null;
      ws.close();
    }
    clearTimeout(reconnectTimer);

    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const url = `${proto}//${location.host}/ws/mobile?token=${encodeURIComponent(
      authToken
    )}&machine=${encodeURIComponent(targetMachineId)}`;
    ws = new WebSocket(url);
    ws.binaryType = "arraybuffer";

    ws.onopen = () => {
      wsDot.classList.add("online");
      fpsLatencyLabel.textContent = "Trực tuyến • Sẵn sàng điều khiển";
      pushStreamConfig();
    };

    ws.onmessage = async (event) => {
      if (typeof event.data === "string") {
        try {
          const msg = JSON.parse(event.data);
          if (msg.type === "screen_status") {
            if (msg.locked) {
              lockBannerText.textContent = msg.message || "Máy đang khóa hoặc ngoại tuyến";
              lockBanner.classList.remove("hidden");
            } else {
              lockBanner.classList.add("hidden");
            }
          } else if (msg.type === "input_focus" && msg.focused) {
            if (activeTab === "tab-screen" && kbDrawer.classList.contains("hidden")) {
              openKeyboardDrawer();
            }
          } else if (msg.type === "pong" && msg.ts) {
            lastPingMs = Math.round(performance.now() - msg.ts);
          }
        } catch (_) {}
        return;
      }

      const buffer = event.data;
      if (buffer.byteLength <= 16) {
        sendWs({ type: "ack" });
        return;
      }
      const view = new DataView(buffer, 0, 16);
      const monW = view.getUint16(4, true) || 1920;
      const monH = view.getUint16(6, true) || 1080;
      const curX = view.getInt16(8, true);
      const curY = view.getInt16(10, true);
      const imgW = view.getUint16(12, true);
      const imgH = view.getUint16(14, true);

      try {
        lockBanner.classList.add("hidden");
        const blob = new Blob([new Uint8Array(buffer, 16)], { type: "image/jpeg" });
        const bitmap = await createImageBitmap(blob);
        if (canvas.width !== imgW || canvas.height !== imgH) {
          canvas.width = imgW;
          canvas.height = imgH;
        }
        ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        bitmap.close();

        if (curX >= 0 && curY >= 0 && curX <= monW && curY <= monH) {
          drawRemoteCursor((curX / monW) * canvas.width, (curY / monH) * canvas.height);
        }

        frameCount++;
        const now = performance.now();
        if (now - lastFpsTick >= 1000) {
          const fps = Math.round((frameCount * 1000) / (now - lastFpsTick));
          frameCount = 0;
          lastFpsTick = now;
          const pingTxt = lastPingMs > 0 ? ` • ${lastPingMs}ms` : "";
          fpsLatencyLabel.textContent = `${fps} FPS${pingTxt}`;
          sendWs({ type: "ping", ts: performance.now() });
        }
      } catch (_) {
      } finally {
        sendWs({ type: "ack" });
      }
    };

    ws.onclose = (ev) => {
      wsDot.classList.remove("online");
      if (ev.code === 4401) {
        handleLogout("Phiên đăng nhập hết hạn, vui lòng đăng nhập lại.");
        return;
      }
      fpsLatencyLabel.textContent = "Mất kết nối, đang thử lại...";
      clearTimeout(reconnectTimer);
      reconnectTimer = setTimeout(connectWebSocket, 1800);
    };
  }

  qualitySelect.addEventListener("change", pushStreamConfig);

  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      sendWs({ type: "config", paused: true });
    } else if (authToken) {
      if (!ws || ws.readyState !== WebSocket.OPEN) {
        connectWebSocket();
      } else {
        pushStreamConfig();
      }
    }
  });

  // ---------- Control Layout Mode Switch ----------
  modeLaptopBtn.addEventListener("click", () => {
    controlLayout = "laptop";
    tabScreen.classList.remove("full-direct-mode");
    modeLaptopBtn.classList.add("active");
    modeDirectBtn.classList.remove("active");
  });

  modeDirectBtn.addEventListener("click", () => {
    controlLayout = "direct";
    tabScreen.classList.add("full-direct-mode");
    modeDirectBtn.classList.add("active");
    modeLaptopBtn.classList.remove("active");
    showToast("Chế độ chạm trực tiếp lên màn hình & bút S Pen");
  });

  // ---------- Dedicated Laptop Touchpad ----------
  const padPointers = new Map();
  let padPrimary = null;
  let lastTapEndTime = 0;
  let tapDragActive = false;
  let padTwoMoved = false;
  let padLastMidY = 0;
  let lastPadSend = 0;

  touchpadArea.addEventListener("contextmenu", (e) => e.preventDefault());

  touchpadArea.addEventListener("pointerdown", (e) => {
    touchpadArea.setPointerCapture(e.pointerId);
    padPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

    const rect = touchpadArea.getBoundingClientRect();
    touchGlow.style.left = `${e.clientX - rect.left}px`;
    touchGlow.style.top = `${e.clientY - rect.top}px`;
    touchGlow.classList.add("visible");

    if (padPointers.size === 1) {
      const now = performance.now();
      if (now - lastTapEndTime < 260) {
        tapDragActive = true;
        sendWs({ type: "mouse_btn", button: "left", action: "down" });
        vibrate(14);
      }
      padPrimary = {
        id: e.pointerId,
        startX: e.clientX,
        startY: e.clientY,
        lastX: e.clientX,
        lastY: e.clientY,
        startTime: now,
        moved: false,
      };
    } else if (padPointers.size === 2) {
      if (tapDragActive) {
        sendWs({ type: "mouse_btn", button: "left", action: "up" });
        tapDragActive = false;
      }
      const pts = Array.from(padPointers.values());
      padLastMidY = (pts[0].y + pts[1].y) / 2;
      padTwoMoved = false;
    }
  });

  touchpadArea.addEventListener("pointermove", (e) => {
    if (!padPointers.has(e.pointerId)) return;
    padPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

    const rect = touchpadArea.getBoundingClientRect();
    touchGlow.style.left = `${e.clientX - rect.left}px`;
    touchGlow.style.top = `${e.clientY - rect.top}px`;

    if (padPointers.size === 2) {
      const pts = Array.from(padPointers.values());
      const midY = (pts[0].y + pts[1].y) / 2;
      const dy = midY - padLastMidY;
      if (Math.abs(dy) > 5) {
        padTwoMoved = true;
        sendWs({ type: "mouse_scroll", dy: Math.round(dy * 4) });
        padLastMidY = midY;
      }
      return;
    }

    if (padPointers.size === 1 && padPrimary && padPrimary.id === e.pointerId) {
      const dx = e.clientX - padPrimary.lastX;
      const dy = e.clientY - padPrimary.lastY;
      if (Math.hypot(e.clientX - padPrimary.startX, e.clientY - padPrimary.startY) > 5) {
        padPrimary.moved = true;
      }
      padPrimary.lastX = e.clientX;
      padPrimary.lastY = e.clientY;

      const now = performance.now();
      if (now - lastPadSend < 12) return;
      lastPadSend = now;

      const baseSens = parseFloat(speedSelect.value || "1.55");
      const velocity = Math.hypot(dx, dy);
      const accel = velocity > 20 ? 1.75 : velocity > 9 ? 1.35 : 1.0;
      const gain = baseSens * accel;

      sendWs({ type: "mouse_move_rel", dx: dx * gain, dy: dy * gain });
    }
  });

  function onTouchpadEnd(e) {
    const prevSize = padPointers.size;
    padPointers.delete(e.pointerId);
    if (padPointers.size === 0) {
      touchGlow.classList.remove("visible");
    }

    if (prevSize === 2 && padPointers.size === 1 && !padTwoMoved) {
      sendWs({ type: "mouse_btn", button: "right", action: "click" });
      vibrate(20);
      padPrimary = null;
      return;
    }

    if (padPrimary && padPrimary.id === e.pointerId) {
      if (tapDragActive) {
        sendWs({ type: "mouse_btn", button: "left", action: "up" });
        tapDragActive = false;
        lastTapEndTime = 0;
      } else if (!padPrimary.moved) {
        const dur = performance.now() - padPrimary.startTime;
        if (dur > 500) {
          sendWs({ type: "mouse_btn", button: "right", action: "click" });
          vibrate(24);
        } else {
          sendWs({ type: "mouse_btn", button: "left", action: "click" });
          vibrate(8);
          lastTapEndTime = performance.now();
        }
      }
      padPrimary = null;
    }
  }

  touchpadArea.addEventListener("pointerup", onTouchpadEnd);
  touchpadArea.addEventListener("pointercancel", onTouchpadEnd);

  // Right-Edge Scroll Strip
  let stripLastY = null;
  scrollStrip.addEventListener("pointerdown", (e) => {
    scrollStrip.setPointerCapture(e.pointerId);
    stripLastY = e.clientY;
    scrollStrip.classList.add("scrolling");
    vibrate(8);
  });

  scrollStrip.addEventListener("pointermove", (e) => {
    if (stripLastY === null) return;
    const dy = stripLastY - e.clientY;
    if (Math.abs(dy) >= 4) {
      sendWs({ type: "mouse_scroll", dy: Math.round(-dy * 4.5) });
      stripLastY = e.clientY;
    }
  });

  function endStripScroll() {
    stripLastY = null;
    scrollStrip.classList.remove("scrolling");
  }
  scrollStrip.addEventListener("pointerup", endStripScroll);
  scrollStrip.addEventListener("pointercancel", endStripScroll);

  // Physical-Style Laptop Left/Right/Double/Drag Buttons
  hwLeftBtn.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    hwLeftBtn.setPointerCapture(e.pointerId);
    hwLeftBtn.classList.add("pressed");
    vibrate(12);
    sendWs({ type: "mouse_btn", button: "left", action: "down" });
  });

  function releaseHwLeft() {
    if (!hwLeftBtn.classList.contains("pressed")) return;
    hwLeftBtn.classList.remove("pressed");
    sendWs({ type: "mouse_btn", button: "left", action: "up" });
  }
  hwLeftBtn.addEventListener("pointerup", releaseHwLeft);
  hwLeftBtn.addEventListener("pointercancel", releaseHwLeft);

  hwRightBtn.addEventListener("click", () => {
    vibrate(16);
    sendWs({ type: "mouse_btn", button: "right", action: "click" });
  });

  hwDoubleBtn.addEventListener("click", () => {
    vibrate(14);
    sendWs({ type: "mouse_btn", button: "left", action: "double" });
  });

  hwDragBtn.addEventListener("click", () => {
    dragLockActive = !dragLockActive;
    hwDragBtn.classList.toggle("pressed", dragLockActive);
    vibrate(18);
    sendWs({ type: "mouse_btn", button: "left", action: dragLockActive ? "down" : "up" });
    showToast(dragLockActive ? "Đang khóa giữ chuột trái để kéo thả" : "Đã nhả giữ kéo");
  });

  // ---------- Top Monitor Pinch-Zoom & S Pen Direct Touch ----------
  function applyCanvasTransform() {
    if (zoom <= 1.01) {
      zoom = 1;
      panX = 0;
      panY = 0;
      resetZoomBtn.classList.add("hidden");
    } else {
      resetZoomBtn.classList.remove("hidden");
      resetZoomBtn.textContent = `🔍 ${Math.round(zoom * 100)}%`;
    }
    canvas.style.transform = `translate(${panX}px, ${panY}px) scale(${zoom})`;
  }

  resetZoomBtn.addEventListener("click", () => {
    zoom = 1;
    panX = 0;
    panY = 0;
    applyCanvasTransform();
  });

  function clientToNormalized(clientX, clientY) {
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return { nx: 0.5, ny: 0.5 };
    return {
      nx: Math.max(0, Math.min(1, (clientX - rect.left) / rect.width)),
      ny: Math.max(0, Math.min(1, (clientY - rect.top) / rect.height)),
    };
  }

  const monPointers = new Map();
  let monLastDist = 0;
  let monLastMid = null;
  let monDirectDown = false;

  viewportWrap.addEventListener("contextmenu", (e) => e.preventDefault());

  viewportWrap.addEventListener("pointerdown", (e) => {
    viewportWrap.setPointerCapture(e.pointerId);
    monPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

    if (monPointers.size === 2) {
      if (monDirectDown) {
        sendWs({ type: "mouse_btn", button: "left", action: "up" });
        monDirectDown = false;
      }
      const pts = Array.from(monPointers.values());
      monLastDist = Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y);
      monLastMid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
      return;
    }

    if (monPointers.size === 1 && (controlLayout === "direct" || e.pointerType === "pen")) {
      const { nx, ny } = clientToNormalized(e.clientX, e.clientY);
      if (e.button === 2 || e.buttons === 2) {
        sendWs({ type: "mouse_btn", button: "right", action: "click", nx, ny });
      } else {
        sendWs({ type: "mouse_btn", button: "left", action: "down", nx, ny });
        monDirectDown = true;
      }
    }
  });

  viewportWrap.addEventListener("pointermove", (e) => {
    if (e.pointerType === "pen" && e.buttons === 0 && !monPointers.has(e.pointerId)) {
      const { nx, ny } = clientToNormalized(e.clientX, e.clientY);
      sendWs({ type: "mouse_move_abs", nx, ny });
      return;
    }

    if (!monPointers.has(e.pointerId)) return;
    monPointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

    if (monPointers.size === 2) {
      const pts = Array.from(monPointers.values());
      const dist = Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y);
      const mid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
      if (monLastDist > 0 && Math.abs(dist - monLastDist) > 6) {
        zoom = Math.max(1, Math.min(4, zoom * (dist / monLastDist)));
        monLastDist = dist;
        applyCanvasTransform();
      } else if (zoom > 1.02 && monLastMid) {
        panX += mid.x - monLastMid.x;
        panY += mid.y - monLastMid.y;
        monLastMid = mid;
        applyCanvasTransform();
      }
      return;
    }

    if (monPointers.size === 1 && (controlLayout === "direct" || e.pointerType === "pen")) {
      const { nx, ny } = clientToNormalized(e.clientX, e.clientY);
      sendWs({ type: "mouse_move_abs", nx, ny });
    }
  });

  function onMonitorPointerEnd(e) {
    monPointers.delete(e.pointerId);
    if (monDirectDown && monPointers.size === 0) {
      const { nx, ny } = clientToNormalized(e.clientX, e.clientY);
      sendWs({ type: "mouse_btn", button: "left", action: "up", nx, ny });
      monDirectDown = false;
    }
  }
  viewportWrap.addEventListener("pointerup", onMonitorPointerEnd);
  viewportWrap.addEventListener("pointercancel", onMonitorPointerEnd);

  // ---------- Native Phone Keyboard Live Typing (Vietnamese Telex/VNI Ready!) ----------
  function resetLiveKbBuffer() {
    liveKbArea.value = KB_SENTINEL;
    prevKbValue = KB_SENTINEL;
    try {
      liveKbArea.setSelectionRange(KB_SENTINEL.length, KB_SENTINEL.length);
    } catch (_) {}
  }

  function openKeyboardDrawer() {
    if (activeTab !== "tab-screen") switchTab("tab-screen");
    kbDrawer.classList.remove("hidden");
    if (kbLiveMode) resetLiveKbBuffer();
    liveKbArea.focus();
    if (window.RustHubNative && typeof window.RustHubNative.showKeyboard === "function") {
      try {
        window.RustHubNative.showKeyboard();
      } catch (_) {}
    }
  }

  function closeKeyboardDrawer() {
    liveKbArea.blur();
    kbDrawer.classList.add("hidden");
  }

  toggleKbBtn.addEventListener("click", () => {
    if (kbDrawer.classList.contains("hidden")) openKeyboardDrawer();
    else closeKeyboardDrawer();
  });

  kbCloseBtn.addEventListener("click", closeKeyboardDrawer);

  kbModeLiveBtn.addEventListener("click", () => {
    kbLiveMode = true;
    kbModeLiveBtn.classList.add("active");
    kbModeBatchBtn.classList.remove("active");
    kbBatchSendBtn.classList.add("hidden");
    liveKbArea.placeholder = "Gõ bàn phím S25 Ultra (Tiếng Việt có dấu / Giọng nói)...";
    resetLiveKbBuffer();
    liveKbArea.focus();
  });

  kbModeBatchBtn.addEventListener("click", () => {
    kbLiveMode = false;
    kbModeBatchBtn.classList.add("active");
    kbModeLiveBtn.classList.remove("active");
    kbBatchSendBtn.classList.remove("hidden");
    liveKbArea.value = "";
    liveKbArea.placeholder = "Soạn cả câu văn bản rồi bấm Gửi...";
    liveKbArea.focus();
  });

  function sendAtomicReplace(backspaces, text) {
    if (backspaces <= 0 && !text) return;
    if (!sendWs({ type: "key_replace", backspaces, text })) {
      apiFetch("/api/machine/input", {
        method: "POST",
        json: { machine_id: targetMachineId, type: "key_replace", backspaces, text },
      }).catch(() => {});
    }
  }

  liveKbArea.addEventListener("compositionstart", () => {
    kbComposing = true;
  });

  liveKbArea.addEventListener("compositionend", () => {
    kbComposing = false;
  });

  liveKbArea.addEventListener("keydown", (e) => {
    if (!kbLiveMode) {
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        kbBatchSendBtn.click();
      }
      return;
    }
    if (e.key === "Backspace" && liveKbArea.value.length <= KB_SENTINEL.length) {
      e.preventDefault();
      sendAtomicReplace(1, "");
      resetLiveKbBuffer();
    } else if (e.key === "Enter") {
      e.preventDefault();
      sendWs({ type: "key_hotkey", keys: ["enter"] });
      resetLiveKbBuffer();
    }
  });

  liveKbArea.addEventListener("input", () => {
    if (!kbLiveMode) return;
    const cur = liveKbArea.value;

    const minLen = Math.min(prevKbValue.length, cur.length);
    let prefixLen = 0;
    while (prefixLen < minLen && prevKbValue[prefixLen] === cur[prefixLen]) {
      prefixLen++;
    }

    const deletedCount = prevKbValue.length - prefixLen;
    const insertedText = cur.slice(prefixLen);

    if (deletedCount > 0 || insertedText.length > 0) {
      sendAtomicReplace(deletedCount, insertedText);
    }

    if (cur.length < KB_SENTINEL.length || cur.includes("\n")) {
      resetLiveKbBuffer();
    } else if (!kbComposing && cur.endsWith(" ") && cur.length > 35) {
      resetLiveKbBuffer();
    } else {
      prevKbValue = cur;
    }
  });

  kbBatchSendBtn.addEventListener("click", () => {
    const txt = liveKbArea.value;
    if (!txt) {
      sendWs({ type: "key_hotkey", keys: ["enter"] });
      return;
    }
    sendAtomicReplace(0, txt);
    liveKbArea.value = "";
    liveKbArea.focus();
  });

  document.querySelectorAll("[data-hotkey]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const keys = btn.dataset.hotkey.split("+");
      vibrate(10);
      if (!sendWs({ type: "key_hotkey", keys })) {
        await apiFetch("/api/machine/input", {
          method: "POST",
          json: { machine_id: targetMachineId, type: "key_hotkey", keys },
        }).catch(() => {});
      }
    });
  });

  // ---------- Tab 2: PC Room & Fleet Dashboard (1 Teacher + 40 Students) ----------
  const roomsStrip = document.getElementById("rooms-strip");
  const classroomHostBox = document.getElementById("classroom-host-box");
  const fleetGrid = document.getElementById("fleet-grid");
  const fleetSummaryLabel = document.getElementById("fleet-summary-label");
  const btnFleetMode40 = document.getElementById("btn-fleet-mode-40");
  const btnFleetModeCards = document.getElementById("btn-fleet-mode-cards");
  let fleetViewMode = "40"; // '40' | 'cards'

  // Modals
  const modalAddPc = document.getElementById("modal-add-pc");
  const addPcRoom = document.getElementById("add-pc-room");
  const modalIntervene = document.getElementById("modal-intervene");
  let interveneTarget = null; // machine object or { isRoom: true, roomId }

  btnFleetMode40.addEventListener("click", () => {
    fleetViewMode = "40";
    btnFleetMode40.classList.add("active");
    btnFleetModeCards.classList.remove("active");
    fleetGrid.className = "seats-grid-40";
    renderFleetGrid();
  });

  btnFleetModeCards.addEventListener("click", () => {
    fleetViewMode = "cards";
    btnFleetModeCards.classList.add("active");
    btnFleetMode40.classList.remove("active");
    fleetGrid.className = "fleet-grid";
    renderFleetGrid();
  });

  function openAddPcModal(seatNo = "") {
    addPcRoom.innerHTML = "";
    roomsCache.forEach((r) => {
      const opt = document.createElement("option");
      opt.value = r.id;
      opt.textContent = r.name;
      if (r.id === selectedRoomId) opt.selected = true;
      addPcRoom.appendChild(opt);
    });
    document.getElementById("add-pc-seat").value = seatNo ? String(seatNo) : "";
    modalAddPc.classList.remove("hidden");
  }

  document.getElementById("btn-open-add-pc").addEventListener("click", () => openAddPcModal(""));
  document.getElementById("close-add-pc").addEventListener("click", () => modalAddPc.classList.add("hidden"));

  document.getElementById("add-pc-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const room_id = addPcRoom.value || "room-01";
    const name = document.getElementById("add-pc-name").value.trim();
    const ip = document.getElementById("add-pc-ip").value.trim();
    const mac = document.getElementById("add-pc-mac").value.trim();
    const seat = parseInt(document.getElementById("add-pc-seat").value || "0", 10) || 0;
    try {
      const res = await apiFetch("/api/machine/add", {
        method: "POST",
        json: { room_id, name, ip, mac, seat },
      });
      showToast(res.message);
      document.getElementById("add-pc-form").reset();
      modalAddPc.classList.add("hidden");
      refreshFleetData(true);
    } catch (err) {
      showToast(err.message);
    }
  });

  function openInterveneModal(target) {
    interveneTarget = target;
    const titleEl = document.getElementById("intervene-title");
    const metaEl = document.getElementById("intervene-meta");
    const actEl = document.getElementById("intervene-actions");
    actEl.innerHTML = "";

    const notesBtn = document.getElementById("btn-intervene-notes");
    if (notesBtn) {
      notesBtn.classList.toggle("hidden", !!target.isRoom);
    }

    if (target.isRoom) {
      titleEl.textContent = `🏫 Cả phòng: ${selectedRoomId === "all" ? "Tất cả" : selectedRoomId}`;
      metaEl.textContent = "Chuyển dữ liệu, cài đặt phần mềm hoặc đóng/mở hàng loạt toàn bộ máy đang Online trong phòng.";
      [
        { lbl: "⚡ Bật cả phòng", act: "wol" },
        { lbl: "❄️ Đóng băng phòng", act: "freeze" },
        { lbl: "☀️ Mở đóng băng", act: "unfreeze" },
        { lbl: "🔒 Khóa cả phòng", act: "lock" },
        { lbl: "⏻ Tắt cả phòng", act: "shutdown" },
      ].forEach((b) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "macro-btn";
        btn.textContent = b.lbl;
        btn.addEventListener("click", async () => {
          if (b.act === "shutdown" && !confirm("Tắt toàn bộ máy nhánh trong phòng?")) return;
          const res = await apiFetch("/api/room/command", {
            method: "POST",
            json: { room_id: selectedRoomId, action: b.act, message: "Quản trị viên tạm khóa phòng." },
          });
          showToast(res.message);
        });
        actEl.appendChild(btn);
      });
    } else {
      const m = target;
      titleEl.textContent = m.seat ? `Máy ${String(m.seat).padStart(2, "0")} — ${m.name}` : m.name;
      metaEl.textContent = `IP: ${m.ip} • MAC: ${m.mac || "N/A"} • ${m.online ? `Online (CPU ${m.cpu}% | RAM ${m.ram_pct}%)` : "Đang tắt / Offline"}`;

      const addActBtn = (lbl, fn) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "macro-btn";
        btn.textContent = lbl;
        btn.addEventListener("click", fn);
        actEl.appendChild(btn);
      };

      if (m.online) {
        addActBtn("🖱️ Điều khiển", () => {
          modalIntervene.classList.add("hidden");
          selectTargetMachine(m.id);
        });
        if (!m.is_host) {
          addActBtn(m.frozen ? "☀️ Mở đóng băng" : "❄️ Đóng băng", async () => {
            const act = m.frozen ? "unfreeze" : "freeze";
            const res = await apiFetch("/api/machine/command", {
              method: "POST",
              json: { machine_id: m.id, action: act },
            });
            showToast(res.message);
            modalIntervene.classList.add("hidden");
            refreshFleetData(true);
          });
          addActBtn(m.locked ? "🔓 Mở khóa" : "🔒 Khóa màn", async () => {
            const act = m.locked ? "unlock" : "lock";
            const res = await apiFetch("/api/machine/command", {
              method: "POST",
              json: { machine_id: m.id, action: act, message: "Quản trị viên đang tạm khóa." },
            });
            showToast(res.message);
            modalIntervene.classList.add("hidden");
            refreshFleetData(true);
          });
        }
        addActBtn("📢 Nhắn tin", async () => {
          const msg = prompt(`Gửi thông báo tới ${m.name}:`);
          if (!msg) return;
          const res = await apiFetch("/api/machine/command", {
            method: "POST",
            json: { machine_id: m.id, action: "alert", message: msg },
          });
          showToast(res.message);
        });
        addActBtn("🔄 Khởi động lại", async () => {
          if (!confirm(`Khởi động lại ${m.name}?`)) return;
          const res = await apiFetch("/api/machine/command", {
            method: "POST",
            json: { machine_id: m.id, action: "restart" },
          });
          showToast(res.message);
        });
        addActBtn("⏻ Tắt máy", async () => {
          if (!confirm(`Tắt nguồn ${m.name}?`)) return;
          const res = await apiFetch("/api/machine/command", {
            method: "POST",
            json: { machine_id: m.id, action: "shutdown" },
          });
          showToast(res.message);
        });
      } else {
        addActBtn("⚡ Bật máy (WoL)", async () => {
          try {
            const res = await apiFetch("/api/machine/command", {
              method: "POST",
              json: { machine_id: m.id, action: "wol" },
            });
            showToast(res.message);
          } catch (err) {
            showToast(err.message);
          }
        });
        if (!m.is_host) {
          addActBtn("🗑️ Xóa máy", async () => {
            if (!confirm(`Xóa ${m.name} khỏi phòng?`)) return;
            const res = await apiFetch("/api/machine/delete", {
              method: "POST",
              json: { machine_id: m.id },
            });
            showToast(res.message);
            modalIntervene.classList.add("hidden");
            refreshFleetData(true);
          });
        }
      }
    }

    modalIntervene.classList.remove("hidden");
  }

  document.getElementById("btn-open-room-push").addEventListener("click", () => {
    openInterveneModal({ isRoom: true });
  });
  document.getElementById("close-intervene").addEventListener("click", () => {
    modalIntervene.classList.add("hidden");
  });

  document.getElementById("push-file-picker").addEventListener("change", async (e) => {
    const file = e.target.files && e.target.files[0];
    if (!file || !interveneTarget) return;
    const destDir = document.getElementById("push-dest-input").value.trim();
    const runAfter = document.getElementById("push-run-check").checked ? "1" : "0";
    const targetParam = interveneTarget.isRoom
      ? `room_id=${encodeURIComponent(selectedRoomId)}`
      : `machine_id=${encodeURIComponent(interveneTarget.id)}`;
    const url = `/api/machine/push-file?${targetParam}&name=${encodeURIComponent(file.name)}&dest_dir=${encodeURIComponent(destDir)}&run_after=${runAfter}`;
    showToast(`Đang gửi ${file.name}...`);
    try {
      const res = await apiFetch(url, { method: "POST", body: file });
      showToast(res.message);
      modalIntervene.classList.add("hidden");
    } catch (err) {
      showToast(err.message);
    }
    e.target.value = "";
  });

  document.getElementById("winget-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const pkg = document.getElementById("winget-pkg-input").value.trim();
    if (!pkg || !interveneTarget) return;
    try {
      const res = interveneTarget.isRoom
        ? await apiFetch("/api/room/command", {
            method: "POST",
            json: { room_id: selectedRoomId, action: "install_winget", url: pkg },
          })
        : await apiFetch("/api/machine/command", {
            method: "POST",
            json: { machine_id: interveneTarget.id, action: "install_winget", url: pkg },
          });
      showToast(res.message);
      document.getElementById("winget-pkg-input").value = "";
    } catch (err) {
      showToast(err.message);
    }
  });

  async function refreshFleetData(render = true) {
    try {
      const data = await apiFetch("/api/machines");
      roomsCache = data.rooms || [];
      machinesCache = data.machines || [];
      if (currentUser.role !== "admin" && targetMachineId === "HOST-PC") {
        if (machinesCache.length > 0) {
          targetMachineId = machinesCache[0].id;
          sendWsJson({ type: "switch_machine", machine_id: targetMachineId });
        } else {
          targetMachineId = "";
        }
      }
      updateTopBarTitle();
      if (render) {
        renderRoomsStrip();
        renderFleetGrid();
      }
    } catch (_) {}
  }

  function renderRoomsStrip() {
    roomsStrip.innerHTML = "";
    const studentPcs = machinesCache.filter((m) => !m.is_host);
    const allPill = document.createElement("button");
    allPill.type = "button";
    allPill.className = "room-pill" + (selectedRoomId === "all" ? " active" : "");
    allPill.textContent = `Tất cả (${studentPcs.filter((m) => m.online).length}/${studentPcs.length})`;
    allPill.addEventListener("click", () => {
      selectedRoomId = "all";
      renderRoomsStrip();
      renderFleetGrid();
    });
    roomsStrip.appendChild(allPill);

    roomsCache.forEach((r) => {
      const inRoom = studentPcs.filter((m) => m.room_id === r.id);
      const onRoom = inRoom.filter((m) => m.online).length;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "room-pill" + (selectedRoomId === r.id ? " active" : "");
      btn.textContent = `${r.name} (${onRoom}/${inRoom.length})`;
      btn.addEventListener("click", () => {
        selectedRoomId = r.id;
        renderRoomsStrip();
        renderFleetGrid();
      });
      roomsStrip.appendChild(btn);
    });
  }

  function renderClassroomHostCard(hostPc) {
    classroomHostBox.innerHTML = "";
    if (!hostPc) return;
    const card = document.createElement("div");
    card.className = "classroom-host-card";

    const thumb = document.createElement("div");
    thumb.className = "host-thumb-mini";
    if (hostPc.thumbnail) {
      const img = document.createElement("img");
      img.src = hostPc.thumbnail;
      img.alt = hostPc.name;
      thumb.appendChild(img);
    }
    thumb.addEventListener("click", () => selectTargetMachine(hostPc.id));

    const info = document.createElement("div");
    info.style.flex = "1";
    info.style.minWidth = "0";
    info.innerHTML = `
      <div style="font-weight:800;font-size:0.86rem;color:#c7d2fe;">👨‍🏫 MÁY GIÁO VIÊN (MÁY CHỦ HUB)</div>
      <div style="font-size:0.76rem;color:#cbd5e1;margin-top:2px;">${hostPc.name} • ${hostPc.ip}</div>
      <div style="font-size:0.71rem;color:#94a3b8;margin-top:2px;">● Online • CPU ${hostPc.cpu}% • RAM ${hostPc.ram_pct}%</div>
    `;

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "chip-btn accent";
    btn.textContent = "🖱️ Điều khiển";
    btn.addEventListener("click", () => selectTargetMachine(hostPc.id));

    card.appendChild(thumb);
    card.appendChild(info);
    card.appendChild(btn);
    classroomHostBox.appendChild(card);
  }

  function renderFleetGrid() {
    const hostPc = machinesCache.find((m) => m.is_host);
    renderClassroomHostCard(hostPc);

    const students = machinesCache.filter(
      (m) => !m.is_host && (selectedRoomId === "all" || m.room_id === selectedRoomId)
    );
    const onCount = students.filter((m) => m.online).length;
    fleetSummaryLabel.textContent = `40 vị trí SV (${onCount}/${students.length} Online)`;

    fleetGrid.innerHTML = "";

    if (fleetViewMode === "40") {
      fleetGrid.className = "seats-grid-40";
      const slots = new Array(40).fill(null);
      const overflow = [];
      students.forEach((m) => {
        if (m.seat >= 1 && m.seat <= 40 && !slots[m.seat - 1]) {
          slots[m.seat - 1] = m;
        } else {
          overflow.push(m);
        }
      });
      overflow.forEach((m) => {
        const idx = slots.findIndex((x) => !x);
        if (idx !== -1) slots[idx] = m;
      });

      slots.forEach((m, idx) => {
        const seatNo = idx + 1;
        if (!m) {
          const empty = document.createElement("div");
          empty.className = "seat-tile empty";
          empty.innerHTML = `<span>M${String(seatNo).padStart(2, "0")}</span><span>+ Thêm</span>`;
          empty.addEventListener("click", () => openAddPcModal(seatNo));
          fleetGrid.appendChild(empty);
          return;
        }

        const tile = document.createElement("div");
        tile.className = "seat-tile" + (m.online ? (m.locked ? " locked" : " online") : "");
        const thumb = document.createElement("div");
        thumb.className = "seat-thumb";
        if (m.online && m.thumbnail) {
          const img = document.createElement("img");
          img.src = m.thumbnail;
          img.alt = m.name;
          thumb.appendChild(img);
        } else {
          thumb.textContent = m.online ? "Live" : "Off";
        }
        const badge = document.createElement("span");
        badge.className = "seat-num-badge";
        badge.style.color = m.online
          ? m.locked
            ? "#fbbf24"
            : m.frozen
            ? "#38bdf8"
            : "#4ade80"
          : "#94a3b8";
        badge.textContent = (m.frozen ? "❄" : "") + `M${String(seatNo).padStart(2, "0")}`;
        thumb.appendChild(badge);

        const nameEl = document.createElement("div");
        nameEl.className = "seat-name";
        nameEl.textContent = m.name;

        tile.appendChild(thumb);
        tile.appendChild(nameEl);
        tile.addEventListener("click", () => openInterveneModal(m));
        fleetGrid.appendChild(tile);
      });
      return;
    }

    fleetGrid.className = "fleet-grid";
    students.forEach((m) => {
      const isCurrent = m.id === targetMachineId;
      const card = document.createElement("div");
      card.className = "pc-card" + (isCurrent ? " current-pc" : "");

      const thumb = document.createElement("div");
      thumb.className = "pc-thumb-box";
      if (m.online && m.thumbnail) {
        const img = document.createElement("img");
        img.src = m.thumbnail;
        img.alt = m.name;
        thumb.appendChild(img);
      } else {
        const ph = document.createElement("div");
        ph.style.color = "#64748b";
        ph.style.fontSize = "0.84rem";
        ph.textContent = m.online ? "🖥️ Đang hoạt động" : "⏻ Ngoại tuyến / Đang tắt";
        thumb.appendChild(ph);
      }

      const pill = document.createElement("span");
      pill.className = "pc-status-pill " + (m.online ? "online" : "offline");
      pill.textContent = m.online
        ? m.locked
          ? "🔒 Đang khóa"
          : `● Online • CPU ${m.cpu}% • RAM ${m.ram_pct}%`
        : "○ Offline / Đã tắt";
      thumb.appendChild(pill);
      thumb.addEventListener("click", () => openInterveneModal(m));
      card.appendChild(thumb);

      const body = document.createElement("div");
      body.className = "pc-card-body";
      const title = document.createElement("div");
      title.className = "pc-card-title";
      title.textContent = `${m.seat ? `[M${String(m.seat).padStart(2, "0")}] ` : ""}${m.name}`;
      const meta = document.createElement("div");
      meta.className = "pc-card-meta";
      meta.textContent = `IP: ${m.ip} • MAC: ${m.mac || "N/A"}`;

      const actions = document.createElement("div");
      actions.className = "pc-card-actions";
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "sec-btn primary";
      btn.textContent = "🛠️ Can thiệp & Điều khiển";
      btn.addEventListener("click", () => openInterveneModal(m));
      actions.appendChild(btn);

      body.appendChild(title);
      body.appendChild(meta);
      body.appendChild(actions);
      card.appendChild(body);
      fleetGrid.appendChild(card);
    });
  }

  document.getElementById("btn-refresh-fleet").addEventListener("click", () => refreshFleetData(true));

  document.querySelectorAll("[data-room-action]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const action = btn.dataset.roomAction;
      let message = "";
      let url = "";
      if (action === "alert") {
        message = prompt("Nhập nội dung thông báo gửi tới cả phòng:") || "";
        if (!message) return;
      } else if (action === "lock") {
        message = prompt("Thông điệp hiển thị khi khóa cả phòng:", "Quản trị viên đang tạm khóa phòng máy.") || "";
      } else if (action === "open_url") {
        url = prompt("Nhập địa chỉ web cần mở trên cả phòng (VD: google.com):") || "";
        if (!url) return;
      } else if (action === "shutdown") {
        if (!confirm("CẢNH BÁO: Bạn có chắc muốn TẮT NGUỒN tất cả máy nhánh trong phòng này?")) return;
      }
      try {
        const res = await apiFetch("/api/room/command", {
          method: "POST",
          json: { room_id: selectedRoomId, action, message, url },
        });
        showToast(res.message);
        refreshFleetData(true);
      } catch (err) {
        showToast(err.message);
      }
    });
  });

  // ---------- Tab 3: Clipboard & URL ----------
  const clipboardBox = document.getElementById("clipboard-textarea");
  document.getElementById("btn-pull-clipboard").addEventListener("click", async () => {
    try {
      const data = await apiFetch("/api/clipboard");
      clipboardBox.value = data.text || "";
      showToast("Đã lấy nội dung Clipboard từ máy chủ");
    } catch (err) {
      showToast(err.message);
    }
  });

  document.getElementById("btn-push-clipboard").addEventListener("click", async () => {
    try {
      const data = await apiFetch("/api/clipboard", {
        method: "POST",
        json: { text: clipboardBox.value },
      });
      showToast(data.message);
    } catch (err) {
      showToast(err.message);
    }
  });

  document.getElementById("open-url-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const input = document.getElementById("open-url-input");
    const url = input.value.trim();
    if (!url) return;
    try {
      const res = await apiFetch("/api/machine/command", {
        method: "POST",
        json: { machine_id: targetMachineId, action: "open_url", url },
      });
      input.value = "";
      showToast(res.message);
    } catch (err) {
      showToast(err.message);
    }
  });

  // ---------- Tab 4: Host PC Files ----------
  function formatBytes(bytes) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  async function loadFileRoots() {
    const strip = document.getElementById("file-roots-strip");
    if (strip.children.length > 0) return;
    try {
      const data = await apiFetch("/api/files/roots");
      strip.innerHTML = "";
      data.roots.forEach((r) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "chip-btn";
        b.textContent = r.label;
        b.addEventListener("click", () => loadDirectory(r.path));
        strip.appendChild(b);
      });
    } catch (_) {}
  }

  async function loadDirectory(targetPath = "") {
    const listEl = document.getElementById("file-list");
    const pathBar = document.getElementById("current-path-bar");
    try {
      const q = targetPath ? `?path=${encodeURIComponent(targetPath)}` : "";
      const data = await apiFetch(`/api/files/list${q}`);
      currentDirPath = data.current_path;
      parentDirPath = data.parent_path;
      pathBar.textContent = currentDirPath;
      listEl.innerHTML = "";

      data.items.forEach((item) => {
        const row = document.createElement("div");
        row.className = "file-row";

        const info = document.createElement("div");
        info.className = "file-info";

        const nameEl = document.createElement("div");
        nameEl.className = "file-name";
        nameEl.textContent = `${item.is_dir ? "📁" : "📄"} ${item.name}`;

        const metaEl = document.createElement("div");
        metaEl.className = "file-meta";
        metaEl.textContent = item.is_dir
          ? `Thư mục • ${item.modified}`
          : `${formatBytes(item.size)} • ${item.modified}`;

        info.appendChild(nameEl);
        info.appendChild(metaEl);
        row.appendChild(info);

        if (item.is_dir) {
          info.addEventListener("click", () => loadDirectory(item.path));
        } else {
          const dlBtn = document.createElement("a");
          dlBtn.className = "chip-btn accent";
          dlBtn.style.textDecoration = "none";
          dlBtn.textContent = "⬇️ Tải";
          dlBtn.href = `/api/files/download?path=${encodeURIComponent(item.path)}&token=${encodeURIComponent(authToken)}`;
          dlBtn.setAttribute("download", item.name);
          row.appendChild(dlBtn);
        }
        listEl.appendChild(row);
      });
    } catch (err) {
      showToast(err.message);
    }
  }

  document.getElementById("btn-parent-dir").addEventListener("click", () => {
    if (parentDirPath) loadDirectory(parentDirPath);
  });

  document.getElementById("file-upload-input").addEventListener("change", async (e) => {
    const files = Array.from(e.target.files || []);
    if (!files.length) return;
    showToast(`Đang tải lên ${files.length} tệp...`);
    for (const f of files) {
      try {
        const url = `/api/files/upload?dir=${encodeURIComponent(currentDirPath || "")}&name=${encodeURIComponent(f.name)}`;
        const res = await apiFetch(url, { method: "POST", body: f });
        showToast(res.message);
      } catch (err) {
        showToast(err.message);
      }
    }
    e.target.value = "";
    loadDirectory(currentDirPath);
  });

  // ---------- Tab 5: System Stats, Processes & Power ----------
  async function refreshSystemStats() {
    try {
      await refreshFleetData(false);
      const pc = machinesCache.find((m) => m.id === targetMachineId);
      if (pc) {
        document.getElementById("stat-cpu").textContent = `${pc.cpu}%`;
        document.getElementById("bar-cpu").style.width = `${Math.min(100, pc.cpu)}%`;
        document.getElementById("stat-ram").textContent = `${pc.ram_pct}%`;
        document.getElementById("bar-ram").style.width = `${Math.min(100, pc.ram_pct)}%`;
        document.getElementById("system-detail-text").textContent =
          `Máy: ${pc.name} (${pc.ip}) • MAC: ${pc.mac || "N/A"} • Cửa sổ: ${pc.active_window || "Desktop"}`;
      }

      const data = await apiFetch(`/api/machine/processes?machine_id=${encodeURIComponent(targetMachineId)}`);
      const procList = document.getElementById("process-list");
      procList.innerHTML = "";
      (data.processes || []).slice(0, 15).forEach((p) => {
        const row = document.createElement("div");
        row.className = "proc-row";

        const label = document.createElement("span");
        label.textContent = `${p.name} (${p.memMb} MB) — ${p.title || ""}`.slice(0, 56);

        const killBtn = document.createElement("button");
        killBtn.type = "button";
        killBtn.className = "chip-btn";
        killBtn.style.color = "#fca5a5";
        killBtn.textContent = "Đóng";
        killBtn.addEventListener("click", async () => {
          if (!confirm(`Đóng ứng dụng "${p.name}"?`)) return;
          const res = await apiFetch("/api/machine/command", {
            method: "POST",
            json: { machine_id: targetMachineId, action: "kill_process", pid: p.pid },
          });
          showToast(res.message);
          setTimeout(refreshSystemStats, 600);
        });

        row.appendChild(label);
        row.appendChild(killBtn);
        procList.appendChild(row);
      });
    } catch (err) {
      showToast(err.message);
    }
  }

  document.getElementById("btn-refresh-stats").addEventListener("click", refreshSystemStats);

  document.querySelectorAll("[data-power]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const action = btn.dataset.power;
      if (["sleep", "restart", "shutdown"].includes(action)) {
        if (!confirm(`Xác nhận gửi lệnh "${action.toUpperCase()}" tới máy đang chọn?`)) return;
      }
      try {
        const res = await apiFetch("/api/machine/command", {
          method: "POST",
          json: { machine_id: targetMachineId, action },
        });
        showToast(res.message);
      } catch (err) {
        showToast(err.message);
      }
    });
  });

  document.getElementById("btn-wol-active").addEventListener("click", async () => {
    try {
      const res = await apiFetch("/api/machine/command", {
        method: "POST",
        json: { machine_id: targetMachineId, action: "wol" },
      });
      showToast(res.message);
    } catch (err) {
      showToast(err.message);
    }
  });

  document.getElementById("change-code-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const oldInput = document.getElementById("old-code-input");
    const newInput = document.getElementById("new-code-input");
    try {
      const res = await apiFetch("/api/auth/change-pin", {
        method: "POST",
        json: { current_pin: oldInput.value, new_pin: newInput.value },
      });
      authToken = res.token;
      localStorage.setItem(TOKEN_KEY, authToken);
      oldInput.value = "";
      newInput.value = "";
      showToast(res.message);
    } catch (err) {
      showToast(err.message);
    }
  });

  // ---------- Tab Navigation ----------
  function switchTab(targetId) {
    activeTab = targetId;
    document.querySelectorAll(".nav-item").forEach((b) => {
      b.classList.toggle("active", b.dataset.tab === targetId);
    });
    document.querySelectorAll(".tab-panel").forEach((p) => {
      p.classList.toggle("active", p.id === targetId);
    });

    clearInterval(fleetPollTimer);
    pushStreamConfig();

    if (targetId === "tab-fleet") {
      refreshFleetData(true);
      fleetPollTimer = setInterval(() => refreshFleetData(true), 4000);
    } else if (targetId === "tab-files") {
      loadFileRoots();
      if (!currentDirPath) loadDirectory("");
    } else if (targetId === "tab-system") {
      refreshSystemStats();
    }
  }

  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => switchTab(btn.dataset.tab));
  });

  // ---------- Ghi chú bảo trì từng máy & Tài khoản Admin ----------
  const modalMachineNotes = document.getElementById("modal-machine-notes");
  const modalAdminAccounts = document.getElementById("modal-admin-accounts");
  let activeNotesMachineId = "HOST-PC";

  async function loadMachineNotes(machineId) {
    const listEl = document.getElementById("machine-notes-list");
    listEl.innerHTML = "<div style='color:#94a3b8;font-size:0.8rem;'>Đang tải ghi chú...</div>";
    try {
      const res = await apiFetch(`/api/machine/notes?machine_id=${encodeURIComponent(machineId)}`);
      const notes = res.notes || [];
      if (!notes.length) {
        listEl.innerHTML = "<div style='color:#94a3b8;font-size:0.8rem;'>Chưa có ghi chú bảo trì nào.</div>";
        return;
      }
      listEl.innerHTML = "";
      notes.forEach((n) => {
        const card = document.createElement("div");
        card.style.cssText = "background:rgba(15,23,42,0.7);border:1px solid rgba(148,163,184,0.2);border-radius:10px;padding:9px;margin-bottom:8px;font-size:0.8rem;";
        card.innerHTML = `
          <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:4px;">
            <strong>${n.machine_name} • ${n.status}</strong>
            <span style="color:#38bdf8;">📅 ${n.scheduled_date || "Chưa đặt lịch"}</span>
          </div>
          ${n.info ? `<div style="color:#cbd5e1;margin-bottom:3px;">ℹ️ ${n.info}</div>` : ""}
          ${n.parts_note ? `<div style="color:#f8fafc;margin-bottom:4px;">🔧 ${n.parts_note}</div>` : ""}
          <div style="display:flex;justify-content:space-between;align-items:center;color:#94a3b8;font-size:0.72rem;">
            <span>✍️ ${n.author_name} (@${n.author_username}) • ${n.updated_at}</span>
            <span style="display:flex;gap:6px;">
              <button type="button" class="chip-btn note-edit-btn">Sửa</button>
              <button type="button" class="chip-btn note-del-btn" style="color:#fca5a5;">Xóa</button>
            </span>
          </div>
        `;
        card.querySelector(".note-edit-btn").addEventListener("click", () => {
          activeNotesMachineId = n.machine_id;
          document.getElementById("note-edit-id").value = n.id;
          document.getElementById("note-info-input").value = n.info || "";
          document.getElementById("note-status-select").value = n.status || "Bình thường";
          document.getElementById("note-date-input").value = n.scheduled_date || "";
          document.getElementById("note-parts-input").value = n.parts_note || "";
        });
        card.querySelector(".note-del-btn").addEventListener("click", async () => {
          if (!confirm("Xóa ghi chú bảo trì này?")) return;
          const del = await apiFetch("/api/machine/notes/delete", {
            method: "POST",
            json: { machine_id: n.machine_id, note_id: n.id },
          });
          showToast(del.message || "Đã xóa");
          loadMachineNotes(activeNotesMachineId);
        });
        listEl.appendChild(card);
      });
    } catch (err) {
      listEl.innerHTML = `<div style="color:#fca5a5;font-size:0.8rem;">${err.message}</div>`;
    }
  }

  function openMachineNotesModal(machineId, titleText) {
    activeNotesMachineId = machineId || "HOST-PC";
    document.getElementById("notes-machine-title").textContent = `📝 Ghi chú: ${titleText}`;
    document.getElementById("note-edit-id").value = "";
    document.getElementById("machine-note-form").reset();
    document.getElementById("machine-note-form").classList.toggle("hidden", activeNotesMachineId === "all");
    modalMachineNotes.classList.remove("hidden");
    loadMachineNotes(activeNotesMachineId);
  }

  document.getElementById("close-machine-notes").addEventListener("click", () => {
    modalMachineNotes.classList.add("hidden");
  });

  document.getElementById("btn-intervene-notes").addEventListener("click", () => {
    if (!interveneTarget || interveneTarget.isRoom) return;
    modalIntervene.classList.add("hidden");
    openMachineNotesModal(interveneTarget.id, interveneTarget.name || interveneTarget.id);
  });

  document.getElementById("btn-open-all-notes").addEventListener("click", () => {
    openMachineNotesModal("all", "Tất cả máy trong phòng");
  });

  document.getElementById("machine-note-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const res = await apiFetch("/api/machine/notes/save", {
        method: "POST",
        json: {
          machine_id: activeNotesMachineId,
          note_id: document.getElementById("note-edit-id").value || null,
          info: document.getElementById("note-info-input").value,
          status: document.getElementById("note-status-select").value,
          scheduled_date: document.getElementById("note-date-input").value,
          parts_note: document.getElementById("note-parts-input").value,
        },
      });
      showToast(res.message || "Đã lưu ghi chú!");
      document.getElementById("note-edit-id").value = "";
      document.getElementById("machine-note-form").reset();
      loadMachineNotes(activeNotesMachineId);
    } catch (err) {
      showToast(err.message);
    }
  });

  async function renderAdminActivityLogs(filterUsername = "") {
    const label = document.getElementById("admin-log-filter-label");
    const logEl = document.getElementById("admin-activity-list");
    label.textContent = filterUsername ? `🕒 Nhật ký của @${filterUsername}` : "🕒 Nhật ký hoạt động các tài khoản";
    try {
      const res = await apiFetch(`/api/admin/account-notes?username=${encodeURIComponent(filterUsername)}`);
      const logs = res.logs || [];
      if (!logs.length) {
        logEl.innerHTML = "<div style='color:#94a3b8;font-size:0.78rem;'>Chưa có hoạt động nào.</div>";
        return;
      }
      logEl.innerHTML = "";
      logs.slice(0, 80).forEach((l) => {
        const row = document.createElement("div");
        row.style.cssText = "border-bottom:1px solid rgba(148,163,184,0.15);padding:6px 2px;font-size:0.76rem;";
        row.innerHTML = `
          <div><strong style="color:#38bdf8;">@${l.username}</strong> (${l.full_name}) • <span style="color:#fbbf24;">${l.action}</span></div>
          <div style="color:#cbd5e1;">${l.target} — ${l.detail}</div>
          <div style="color:#64748b;font-size:0.7rem;">${l.time}</div>
        `;
        logEl.appendChild(row);
      });
    } catch (err) {
      logEl.innerHTML = `<div style="color:#fca5a5;font-size:0.78rem;">${err.message}</div>`;
    }
  }

  async function openAdminAccountsModal() {
    modalAdminAccounts.classList.remove("hidden");
    const accEl = document.getElementById("admin-accounts-list");
    accEl.innerHTML = "<div style='color:#94a3b8;font-size:0.78rem;'>Đang tải...</div>";
    try {
      const res = await apiFetch("/api/accounts");
      const accs = res.accounts || [];
      if (!accs.length) {
        accEl.innerHTML = "<div style='color:#94a3b8;font-size:0.78rem;'>Chưa có tài khoản nội bộ nào tự đăng ký.</div>";
      } else {
        accEl.innerHTML = "";
        accs.forEach((a) => {
          const item = document.createElement("button");
          item.type = "button";
          item.className = "sec-btn";
          item.style.cssText = "width:100%;text-align:left;margin-bottom:5px;padding:7px 10px;font-size:0.78rem;";
          item.textContent = `👤 ${a.full_name} (@${a.username}) • 📞 ${a.phone} • Đăng nhập: ${a.last_login || a.created_at}`;
          item.addEventListener("click", () => renderAdminActivityLogs(a.username));
          accEl.appendChild(item);
        });
      }
      renderAdminActivityLogs("");
    } catch (err) {
      accEl.innerHTML = `<div style="color:#fca5a5;font-size:0.78rem;">${err.message}</div>`;
    }
  }

  document.getElementById("btn-open-admin-notes").addEventListener("click", openAdminAccountsModal);
  document.getElementById("close-admin-accounts").addEventListener("click", () => {
    modalAdminAccounts.classList.add("hidden");
  });
  document.getElementById("btn-admin-log-all").addEventListener("click", () => renderAdminActivityLogs(""));

  // ---------- Auto Update APK ----------
  async function triggerAppAutoUpdate() {
    if (window.RustHubNative && typeof window.RustHubNative.checkUpdate === "function") {
      showToast("Đang kiểm tra phiên bản APK mới từ máy chủ...");
      window.RustHubNative.checkUpdate();
      return;
    }
    try {
      const res = await fetch("/api/android/version");
      const info = await res.json();
      if (info && info.available) {
        showToast(`Đang tải RustPCHub.apk v${info.versionName}...`);
        window.location.href = "/api/android/app.apk";
      } else {
        showToast("Chưa có file APK trên máy chủ.");
      }
    } catch (err) {
      showToast("Không kiểm tra được bản cập nhật: " + err.message);
    }
  }

  const btnApkUpdateTop = document.getElementById("btn-apk-update");
  if (btnApkUpdateTop) btnApkUpdateTop.addEventListener("click", triggerAppAutoUpdate);
  const btnApkUpdateTab = document.getElementById("btn-check-apk-update-tab");
  if (btnApkUpdateTab) btnApkUpdateTab.addEventListener("click", triggerAppAutoUpdate);
  const apkVerLabel = document.getElementById("apk-version-label");
  if (apkVerLabel) {
    if (window.RustHubNative && typeof window.RustHubNative.getAppVersion === "function") {
      try {
        apkVerLabel.textContent = `Phiên bản App đang cài: v${window.RustHubNative.getAppVersion()}`;
      } catch (_) {}
    } else {
      apkVerLabel.textContent = "Đang chạy trên trình duyệt / PWA";
    }
  }

  // ---------- Boot ----------
  (async () => {
    if (!authToken) return;
    try {
      const info = await apiFetch("/api/auth/verify");
      enterApp(info);
    } catch (_) {
      handleLogout("");
    }
  })();
})();
