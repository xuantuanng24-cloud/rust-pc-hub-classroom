package com.rustpchub.remote;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.DownloadManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class MainActivity extends Activity {

    private static final String PREFS_NAME = "rust_pc_hub_prefs";
    private static final String KEY_LAN_URL = "lan_url";
    private static final String KEY_TUNNEL_URL = "tunnel_url";
    private static final int REQ_FILE_CHOOSER = 1001;
    private static final int REQ_UNKNOWN_SOURCES = 1002;

    private WebView webView;
    private LinearLayout setupPanel;
    private EditText lanInput;
    private EditText tunnelInput;
    private TextView statusLabel;
    private ProgressBar loadingBar;

    private ValueCallback<Uri[]> filePathCallback;
    private File pendingUpdateApk;
    private String activeBaseUrl = "";
    private boolean checkedUpdateThisSession = false;

    private final ExecutorService executor = Executors.newCachedThreadPool();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.parseColor("#060913"));

        // 1. WebView (always loads live UI from LabRemoteServer.exe)
        webView = new WebView(this);
        webView.setBackgroundColor(Color.parseColor("#060913"));
        WebSettings ws = webView.getSettings();
        ws.setJavaScriptEnabled(true);
        ws.setDomStorageEnabled(true);
        ws.setDatabaseEnabled(true);
        ws.setCacheMode(WebSettings.LOAD_NO_CACHE);
        ws.setAllowFileAccess(true);
        ws.setMediaPlaybackRequiresUserGesture(false);
        ws.setUseWideViewPort(true);
        ws.setLoadWithOverviewMode(true);
        CookieManager.getInstance().setAcceptThirdPartyCookies(webView, true);

        webView.addJavascriptInterface(new AndroidBridge(), "RustHubNative");
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                super.onPageFinished(view, url);
                loadingBar.setVisibility(View.GONE);
                if (!checkedUpdateThisSession) {
                    checkedUpdateThisSession = true;
                    checkForApkUpdate(activeBaseUrl, false);
                }
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                if (request.isForMainFrame()) {
                    loadingBar.setVisibility(View.GONE);
                    showSetupPanel("Không kết nối được tới " + activeBaseUrl + ". Hãy kiểm tra lại địa chỉ LAN hoặc Link 4G/5G!");
                }
            }
        });

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> filePathCb, FileChooserParams params) {
                if (filePathCallback != null) {
                    filePathCallback.onReceiveValue(null);
                }
                filePathCallback = filePathCb;
                try {
                    Intent intent = params.createIntent();
                    startActivityForResult(intent, REQ_FILE_CHOOSER);
                } catch (Exception e) {
                    filePathCallback = null;
                    Toast.makeText(MainActivity.this, "Không mở được trình chọn tệp", Toast.LENGTH_SHORT).show();
                    return false;
                }
                return true;
            }
        });

        webView.setDownloadListener((url, userAgent, contentDisposition, mimeType, contentLength) -> {
            try {
                DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url));
                req.setMimeType(mimeType);
                req.addRequestHeader("User-Agent", userAgent);
                String fileName = URLUtil.guessFileName(url, contentDisposition, mimeType);
                req.setTitle(fileName);
                req.setDescription("Đang tải từ Rust PC Hub...");
                req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
                req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName);
                DownloadManager dm = (DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE);
                if (dm != null) {
                    dm.enqueue(req);
                    Toast.makeText(this, "Đang tải " + fileName + " về Downloads...", Toast.LENGTH_SHORT).show();
                }
            } catch (Exception e) {
                Toast.makeText(this, "Lỗi tải tệp: " + e.getMessage(), Toast.LENGTH_LONG).show();
            }
        });

        root.addView(webView, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
        ));

        // 2. Setup / Server Connection Panel
        setupPanel = buildSetupPanel();
        root.addView(setupPanel, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
        ));

        // 3. Loading indicator
        loadingBar = new ProgressBar(this);
        FrameLayout.LayoutParams lpLoad = new FrameLayout.LayoutParams(120, 120, Gravity.CENTER);
        loadingBar.setVisibility(View.GONE);
        root.addView(loadingBar, lpLoad);

        setContentView(root);

        SharedPreferences prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
        String savedLan = prefs.getString(KEY_LAN_URL, "http://10.0.0.51:8080");
        String savedTunnel = prefs.getString(KEY_TUNNEL_URL, "");
        lanInput.setText(savedLan);
        tunnelInput.setText(savedTunnel);

        autoConnectBestUrl(savedLan, savedTunnel);
    }

    private LinearLayout buildSetupPanel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setGravity(Gravity.CENTER);
        panel.setBackgroundColor(Color.parseColor("#060913"));
        int pad = dp(24);
        panel.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("Rust PC Hub — Android");
        title.setTextColor(Color.parseColor("#38BDF8"));
        title.setTextSize(22f);
        title.setGravity(Gravity.CENTER);
        panel.addView(title);

        TextView sub = new TextView(this);
        sub.setText("Tự động cập nhật giao diện & tính năng mới từ máy chủ Windows 10 (v" + BuildConfig.VERSION_NAME + ")");
        sub.setTextColor(Color.parseColor("#94A3B8"));
        sub.setTextSize(13f);
        sub.setGravity(Gravity.CENTER);
        sub.setPadding(0, dp(6), 0, dp(18));
        panel.addView(sub);

        statusLabel = new TextView(this);
        statusLabel.setTextColor(Color.parseColor("#FACC15"));
        statusLabel.setTextSize(13f);
        statusLabel.setGravity(Gravity.CENTER);
        statusLabel.setPadding(0, 0, 0, dp(12));
        panel.addView(statusLabel);

        lanInput = makeInput("Địa chỉ Wi-Fi / LAN (VD: http://10.0.0.51:8080)");
        panel.addView(lanInput);

        tunnelInput = makeInput("Link 4G/5G HTTPS (VD: https://xxxx.trycloudflare.com)");
        LinearLayout.LayoutParams lpTun = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        lpTun.topMargin = dp(10);
        panel.addView(tunnelInput, lpTun);

        Button btnConnect = new Button(this);
        btnConnect.setText("Kết nối Máy chủ & Phòng máy");
        btnConnect.setTextColor(Color.WHITE);
        btnConnect.setBackgroundColor(Color.parseColor("#0284C7"));
        LinearLayout.LayoutParams lpBtn = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, dp(48));
        lpBtn.topMargin = dp(16);
        btnConnect.setOnClickListener(v -> {
            String lan = cleanUrl(lanInput.getText().toString());
            String tun = cleanUrl(tunnelInput.getText().toString());
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit()
                    .putString(KEY_LAN_URL, lan)
                    .putString(KEY_TUNNEL_URL, tun)
                    .apply();
            autoConnectBestUrl(lan, tun);
        });
        panel.addView(btnConnect, lpBtn);

        Button btnCheckUpdate = new Button(this);
        btnCheckUpdate.setText("Kiểm tra cập nhật APK mới");
        btnCheckUpdate.setTextColor(Color.parseColor("#CBD5E1"));
        btnCheckUpdate.setBackgroundColor(Color.parseColor("#1E293B"));
        LinearLayout.LayoutParams lpUpd = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, dp(44));
        lpUpd.topMargin = dp(10);
        btnCheckUpdate.setOnClickListener(v -> {
            String lan = cleanUrl(lanInput.getText().toString());
            String tun = cleanUrl(tunnelInput.getText().toString());
            String target = !lan.isEmpty() ? lan : tun;
            if (!target.isEmpty()) {
                checkForApkUpdate(target, true);
            }
        });
        panel.addView(btnCheckUpdate, lpUpd);

        return panel;
    }

    private EditText makeInput(String hint) {
        EditText et = new EditText(this);
        et.setHint(hint);
        et.setHintTextColor(Color.parseColor("#64748B"));
        et.setTextColor(Color.WHITE);
        et.setBackgroundColor(Color.parseColor("#0F172A"));
        et.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        int p = dp(12);
        et.setPadding(p, p, p, p);
        return et;
    }

    private String cleanUrl(String raw) {
        String s = raw.trim();
        while (s.endsWith("/")) s = s.substring(0, s.length() - 1);
        if (!s.isEmpty() && !s.startsWith("http://") && !s.startsWith("https://")) {
            s = "http://" + s;
        }
        return s;
    }

    private void showSetupPanel(String msg) {
        statusLabel.setText(msg);
        setupPanel.setVisibility(View.VISIBLE);
        webView.setVisibility(View.GONE);
    }

    private void autoConnectBestUrl(String lanUrl, String tunnelUrl) {
        setupPanel.setVisibility(View.GONE);
        webView.setVisibility(View.VISIBLE);
        loadingBar.setVisibility(View.VISIBLE);

        executor.execute(() -> {
            String chosen = "";
            if (!lanUrl.isEmpty() && isServerReachable(lanUrl, 1300)) {
                chosen = lanUrl;
            } else if (!tunnelUrl.isEmpty() && isServerReachable(tunnelUrl, 2500)) {
                chosen = tunnelUrl;
            } else if (!lanUrl.isEmpty()) {
                chosen = lanUrl;
            } else {
                chosen = tunnelUrl;
            }

            final String finalUrl = chosen;
            mainHandler.post(() -> {
                if (finalUrl.isEmpty()) {
                    loadingBar.setVisibility(View.GONE);
                    showSetupPanel("Vui lòng nhập địa chỉ máy chủ LAN hoặc 4G/5G.");
                    return;
                }
                activeBaseUrl = finalUrl;
                webView.loadUrl(finalUrl + "/");
            });
        });
    }

    private boolean isServerReachable(String baseUrl, int timeoutMs) {
        try {
            HttpURLConnection conn = (HttpURLConnection) new URL(baseUrl + "/manifest.json").openConnection();
            conn.setConnectTimeout(timeoutMs);
            conn.setReadTimeout(timeoutMs);
            conn.setRequestMethod("GET");
            int code = conn.getResponseCode();
            conn.disconnect();
            return code == 200;
        } catch (Exception e) {
            return false;
        }
    }

    private void checkForApkUpdate(String baseUrl, boolean showNoUpdateToast) {
        if (baseUrl == null || baseUrl.isEmpty()) return;
        executor.execute(() -> {
            try {
                HttpURLConnection conn = (HttpURLConnection) new URL(baseUrl + "/api/android/version").openConnection();
                conn.setConnectTimeout(3000);
                conn.setReadTimeout(3000);
                if (conn.getResponseCode() != 200) {
                    conn.disconnect();
                    return;
                }
                BufferedReader br = new BufferedReader(new InputStreamReader(conn.getInputStream()));
                StringBuilder sb = new StringBuilder();
                String line;
                while ((line = br.readLine()) != null) sb.append(line);
                br.close();
                conn.disconnect();

                JSONObject obj = new JSONObject(sb.toString());
                boolean hasApk = obj.optBoolean("available", false);
                int remoteCode = obj.optInt("versionCode", 0);
                String remoteName = obj.optString("versionName", "1.0.0");
                String notes = obj.optString("notes", "Cập nhật tính năng mới cho Samsung S25 Ultra");

                mainHandler.post(() -> {
                    if (hasApk && remoteCode > BuildConfig.VERSION_CODE) {
                        new AlertDialog.Builder(MainActivity.this)
                                .setTitle("Có bản cập nhật APK mới (v" + remoteName + ")")
                                .setMessage(notes + "\n\nBạn có muốn tải và cài đặt tự động ngay không?")
                                .setPositiveButton("Cập nhật ngay", (d, w) -> downloadAndInstallApk(baseUrl))
                                .setNegativeButton("Để sau", null)
                                .show();
                    } else if (showNoUpdateToast) {
                        Toast.makeText(MainActivity.this, "Bạn đang dùng bản mới nhất (v" + BuildConfig.VERSION_NAME + ")", Toast.LENGTH_SHORT).show();
                    }
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void downloadAndInstallApk(String baseUrl) {
        Toast.makeText(this, "Đang tải bản cập nhật APK...", Toast.LENGTH_SHORT).show();
        executor.execute(() -> {
            try {
                File cacheDir = new File(getCacheDir(), "apk_updates");
                if (!cacheDir.exists()) cacheDir.mkdirs();
                File outApk = new File(cacheDir, "RustPCHub-update.apk");

                HttpURLConnection conn = (HttpURLConnection) new URL(baseUrl + "/api/android/app.apk").openConnection();
                conn.setConnectTimeout(10000);
                conn.setReadTimeout(20000);
                if (conn.getResponseCode() != 200) {
                    throw new RuntimeException("HTTP " + conn.getResponseCode());
                }
                try (InputStream is = conn.getInputStream(); FileOutputStream fos = new FileOutputStream(outApk)) {
                    byte[] buf = new byte[16384];
                    int n;
                    while ((n = is.read(buf)) > 0) fos.write(buf, 0, n);
                }
                conn.disconnect();

                mainHandler.post(() -> launchApkInstaller(outApk));
            } catch (Exception e) {
                mainHandler.post(() ->
                        Toast.makeText(MainActivity.this, "Lỗi tải APK: " + e.getMessage(), Toast.LENGTH_LONG).show());
            }
        });
    }

    private void launchApkInstaller(File apkFile) {
        if (!getPackageManager().canRequestPackageInstalls()) {
            pendingUpdateApk = apkFile;
            Toast.makeText(this, "Vui lòng cấp quyền 'Cài đặt ứng dụng không rõ nguồn gốc' cho Rust PC Hub", Toast.LENGTH_LONG).show();
            Intent permIntent = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + getPackageName()));
            startActivityForResult(permIntent, REQ_UNKNOWN_SOURCES);
            return;
        }
        Uri contentUri = Uri.parse("content://" + getPackageName() + ".fileprovider/" + apkFile.getName());
        Intent install = new Intent(Intent.ACTION_VIEW);
        install.setDataAndType(contentUri, "application/vnd.android.package-archive");
        install.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
        startActivity(install);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_FILE_CHOOSER) {
            if (filePathCallback == null) return;
            Uri[] results = null;
            if (resultCode == RESULT_OK && data != null) {
                if (data.getClipData() != null) {
                    int count = data.getClipData().getItemCount();
                    results = new Uri[count];
                    for (int i = 0; i < count; i++) {
                        results[i] = data.getClipData().getItemAt(i).getUri();
                    }
                } else if (data.getData() != null) {
                    results = new Uri[]{data.getData()};
                }
            }
            filePathCallback.onReceiveValue(results);
            filePathCallback = null;
        } else if (requestCode == REQ_UNKNOWN_SOURCES) {
            if (pendingUpdateApk != null && getPackageManager().canRequestPackageInstalls()) {
                File f = pendingUpdateApk;
                pendingUpdateApk = null;
                launchApkInstaller(f);
            }
        }
    }

    @Override
    public void onBackPressed() {
        if (webView.getVisibility() == View.VISIBLE && webView.canGoBack()) {
            webView.goBack();
        } else if (setupPanel.getVisibility() == View.GONE) {
            new AlertDialog.Builder(this)
                    .setTitle("Rust PC Hub")
                    .setMessage("Bạn muốn thoát hay đổi địa chỉ Máy chủ?")
                    .setPositiveButton("Thoát App", (d, w) -> finish())
                    .setNeutralButton("Đổi Server / Cập nhật APK", (d, w) -> showSetupPanel("Nhập địa chỉ máy chủ mới:"))
                    .setNegativeButton("Ở lại", null)
                    .show();
        } else {
            super.onBackPressed();
        }
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    public class AndroidBridge {
        @JavascriptInterface
        public void openServerSettings() {
            mainHandler.post(() -> showSetupPanel("Cập nhật địa chỉ máy chủ:"));
        }

        @JavascriptInterface
        public void checkUpdate() {
            mainHandler.post(() -> checkForApkUpdate(activeBaseUrl, true));
        }

        @JavascriptInterface
        public String getAppVersion() {
            return BuildConfig.VERSION_NAME;
        }

        @JavascriptInterface
        public void showKeyboard() {
            mainHandler.post(() -> {
                webView.requestFocus();
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.showSoftInput(webView, InputMethodManager.SHOW_IMPLICIT);
                }
            });
        }
    }
}
