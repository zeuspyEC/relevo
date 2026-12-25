package app.relevo;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.JavascriptInterface;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.google.mlkit.vision.barcode.common.Barcode;
import com.google.mlkit.vision.codescanner.GmsBarcodeScanner;
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions;
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Relevo para Android.
 * 1) La primera vez escanea el QR de la PC (dirección de Tailscale + clave) y lo guarda.
 * 2) Después abre directo la interfaz que sirve la PC, a pantalla completa.
 * 3) Si la PC no responde, explica por qué y ofrece abrir Tailscale o reintentar.
 */
public class MainActivity extends Activity {

    // http://<IP de Tailscale 100.x o nombre *.ts.net>:<puerto>/#k=<clave>
    private static final Pattern PAIR = Pattern.compile(
            "^(http://(?:100\\.\\d{1,3}\\.\\d{1,3}\\.\\d{1,3}|[A-Za-z0-9.-]+\\.ts\\.net|127\\.0\\.0\\.1|localhost):\\d{2,5})/?#k=([A-Za-z0-9_-]{16,})$");
    private static final String PREFS = "relevo";
    private static final int BG = 0xFF04060A, PANEL = 0xFF0A101B, LINE = 0xFF1E3352,
            TEXT = 0xFFEAF6FF, DIM = 0xFF8FA6C4, CYAN = 0xFF38E1FF, BLUE = 0xFF2E6BFF, RED = 0xFFFF2E55;

    private SharedPreferences prefs;
    private FrameLayout root;
    private WebView web;
    private View offline;
    private boolean pageFailed;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        root = new FrameLayout(this);
        root.setBackgroundColor(BG);
        setContentView(root);
        if (prefs.getString("url", null) == null) showPair(null);
        else showWeb();
    }

    // ───────────────────────── Emparejar ─────────────────────────

    private void showPair(String error) {
        destroyWeb();
        root.removeAllViews();

        LinearLayout col = new LinearLayout(this);
        col.setOrientation(LinearLayout.VERTICAL);
        col.setGravity(Gravity.CENTER_HORIZONTAL);
        col.setPadding(dp(28), dp(72), dp(28), dp(28));

        ImageView mark = new ImageView(this);
        mark.setImageResource(R.drawable.ic_mark);
        col.addView(mark, new LinearLayout.LayoutParams(dp(132), dp(132)));

        TextView brand = text("R E L E V O", 26, TEXT, true);
        brand.setShadowLayer(dp(10), 0, 0, 0x8038E1FF);
        col.addView(brand);

        TextView tag = text("Tus sesiones de Claude Code, desde cualquier lugar.", 14, DIM, false);
        tag.setGravity(Gravity.CENTER);
        tag.setPadding(0, dp(8), 0, dp(32));
        col.addView(tag);

        col.addView(step("01", "En la PC, abre Relevo en la bandeja del reloj."));
        col.addView(step("02", "En «Celular», pulsa «Mostrar QR»."));
        col.addView(step("03", "Escanéalo aquí. Solo se hace una vez."));

        Button scan = primary("Escanear QR de la PC");
        scan.setOnClickListener(v -> scan());
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(54));
        lp.topMargin = dp(28);
        col.addView(scan, lp);

        final EditText manual = new EditText(this);
        manual.setHint("o pega el enlace del QR");
        manual.setHintTextColor(0xFF5B7091);
        manual.setTextColor(TEXT);
        manual.setTextSize(13);
        manual.setTypeface(Typeface.MONOSPACE);
        manual.setSingleLine(true);
        manual.setInputType(InputType.TYPE_TEXT_VARIATION_URI);
        manual.setGravity(Gravity.CENTER);
        manual.setBackground(box(PANEL, LINE, 14));
        LinearLayout.LayoutParams mp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(50));
        mp.topMargin = dp(12);
        col.addView(manual, mp);
        manual.setOnEditorActionListener((v, id, ev) -> { tryPair(manual.getText().toString()); return true; });

        if (error != null) {
            TextView err = text(error, 13, RED, false);
            err.setGravity(Gravity.CENTER);
            err.setPadding(0, dp(16), 0, 0);
            col.addView(err);
        }

        android.widget.ScrollView sv = new android.widget.ScrollView(this);
        sv.addView(col);
        root.addView(sv);
    }

    private void scan() {
        GmsBarcodeScannerOptions opts = new GmsBarcodeScannerOptions.Builder()
                .setBarcodeFormats(Barcode.FORMAT_QR_CODE)
                .enableAutoZoom()
                .build();
        GmsBarcodeScanner scanner = GmsBarcodeScanning.getClient(this, opts);
        scanner.startScan()
                .addOnSuccessListener(b -> tryPair(b.getRawValue()))
                .addOnFailureListener(e -> showPair("No se pudo abrir el escáner: " + e.getMessage()
                        + "\nPuedes pegar el enlace del QR en el cuadro."));
    }

    private void tryPair(String raw) {
        if (raw == null) return;
        Matcher m = PAIR.matcher(raw.trim());
        if (!m.matches()) {
            showPair("Ese código no es de Relevo. Escanea el QR que muestra la PC en «Celular → Mostrar QR».");
            return;
        }
        prefs.edit().putString("url", m.group(1) + "/#k=" + m.group(2)).apply();
        vibrate();
        showWeb();
    }

    private void unpair() {
        prefs.edit().remove("url").apply();
        showPair("La clave cambió en la PC. Vuelve a escanear el QR.");
    }

    // ───────────────────────── Interfaz web ─────────────────────────

    @SuppressLint({"SetJavaScriptEnabled", "AddJavascriptInterface"})
    private void showWeb() {
        root.removeAllViews();
        final String url = prefs.getString("url", null);
        if (url == null) { showPair(null); return; }
        final Uri home = Uri.parse(url);

        web = new WebView(this);
        web.setBackgroundColor(BG);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        // Pantalla fija: sin zoom, sin rebote y sin desplazamiento lateral. La letra grande del sistema se respeta hasta 130 %.
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(false);
        s.setSupportZoom(false);
        s.setBuiltInZoomControls(false);
        s.setTextZoom(Math.min(130, Math.round(getResources().getConfiguration().fontScale * 100)));
        web.setOverScrollMode(View.OVER_SCROLL_NEVER);
        web.setHorizontalScrollBarEnabled(false);
        web.setVerticalScrollBarEnabled(false);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setUserAgentString(s.getUserAgentString() + " RelevoApp/2.3.0");
        web.addJavascriptInterface(new Bridge(), "RelevoNative");
        web.setWebChromeClient(new WebChromeClient());
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest req) {
                Uri u = req.getUrl();
                // Solo la PC se abre dentro de la app; todo lo demás (claude.ai, la APK…) va al sistema.
                if (sameOrigin(u, home) && !String.valueOf(u.getPath()).endsWith(".apk")) return false;
                openExternal(u.toString());
                return true;
            }

            @Override
            public void onPageStarted(WebView view, String u, android.graphics.Bitmap icon) { pageFailed = false; }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest req, WebResourceError err) {
                if (req.isForMainFrame()) { pageFailed = true; showOffline(); }
            }

            @Override
            public void onPageFinished(WebView view, String u) { if (!pageFailed) hideOffline(); }
        });
        root.addView(web, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        web.loadUrl(url);
    }

    private static boolean sameOrigin(Uri a, Uri b) {
        return a.getScheme() != null && a.getScheme().equals(b.getScheme())
                && a.getHost() != null && a.getHost().equals(b.getHost()) && a.getPort() == b.getPort();
    }

    private void showOffline() {
        if (offline != null) return;
        LinearLayout col = new LinearLayout(this);
        col.setOrientation(LinearLayout.VERTICAL);
        col.setGravity(Gravity.CENTER);
        col.setPadding(dp(28), dp(28), dp(28), dp(28));
        col.setBackgroundColor(0xF204060A);
        col.setClickable(true);

        View dot = new View(this);
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.OVAL);
        d.setColor(RED);
        dot.setBackground(d);
        col.addView(dot, new LinearLayout.LayoutParams(dp(14), dp(14)));

        TextView t = text("No llego a tu PC", 24, TEXT, true);
        t.setPadding(0, dp(18), 0, dp(10));
        col.addView(t);
        TextView why = text("Revisa que:\n• Tailscale esté conectado en este celular.\n• La PC esté encendida, con Tailscale y Relevo abiertos.",
                14, DIM, false);
        why.setLineSpacing(dp(4), 1f);
        col.addView(why);

        Button retry = primary("Reintentar");
        retry.setOnClickListener(v -> { hideOffline(); if (web != null) web.loadUrl(prefs.getString("url", "")); });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(52));
        lp.topMargin = dp(28);
        col.addView(retry, lp);

        Button ts = ghost("Abrir Tailscale");
        ts.setOnClickListener(v -> {
            Intent i = getPackageManager().getLaunchIntentForPackage("com.tailscale.ipn");
            if (i != null) startActivity(i);
            else openExternal("https://play.google.com/store/apps/details?id=com.tailscale.ipn");
        });
        LinearLayout.LayoutParams lp2 = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(52));
        lp2.topMargin = dp(10);
        col.addView(ts, lp2);

        TextView again = text("Emparejar con otra PC", 13, 0xFF5B7091, false);
        again.setGravity(Gravity.CENTER);
        again.setPadding(0, dp(22), 0, 0);
        again.setOnClickListener(v -> { prefs.edit().remove("url").apply(); showPair(null); });
        col.addView(again);

        offline = col;
        root.addView(col, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
    }

    private void hideOffline() {
        if (offline != null) { root.removeView(offline); offline = null; }
    }

    private void destroyWeb() {
        if (web != null) { web.destroy(); web = null; }
        offline = null;
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (web != null) {
            if (pageFailed) web.loadUrl(prefs.getString("url", ""));
            else web.evaluateJavascript("window.relevoReload && relevoReload()", null);
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (web == null || offline != null) { super.onBackPressed(); return; }
        web.evaluateJavascript(
                "window.relevoBack?relevoBack():0",
                v -> { if (!"1".equals(v)) moveTaskToBack(true); });
    }

    @Override
    protected void onDestroy() { destroyWeb(); super.onDestroy(); }

    // ───────────────────────── Puente con la página ─────────────────────────

    /** Lo que la página puede pedirle a la app. Solo se carga la página de la PC emparejada. */
    final class Bridge {
        @JavascriptInterface public void copy(String text) {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("Relevo", text));
        }
        @JavascriptInterface public void open(String url) {
            if (url != null && url.startsWith("https://")) runOnUiThread(() -> openExternal(url));
        }
        @JavascriptInterface public void vibrate() { runOnUiThread(MainActivity.this::vibrate); }
        @JavascriptInterface public void offline() { runOnUiThread(MainActivity.this::showOffline); }
        @JavascriptInterface public void unpair() { runOnUiThread(MainActivity.this::unpair); }
    }

    private void openExternal(String url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (Exception e) {
            Toast.makeText(this, "No hay una app para abrir el enlace", Toast.LENGTH_SHORT).show();
        }
    }

    private void vibrate() {
        Vibrator v = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
        if (v != null && v.hasVibrator()) v.vibrate(VibrationEffect.createOneShot(40, VibrationEffect.DEFAULT_AMPLITUDE));
    }

    // ───────────────────────── Piezas de interfaz ─────────────────────────

    private int dp(float v) {
        return (int) TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }

    private TextView text(String s, float sp, int color, boolean bold) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(sp);
        t.setTextColor(color);
        if (bold) t.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        return t;
    }

    private View step(String n, String s) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setPadding(0, dp(10), 0, dp(10));
        TextView num = text(n, 13, CYAN, true);
        num.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        num.setPadding(0, 0, dp(14), 0);
        row.addView(num);
        row.addView(text(s, 14, DIM, false));
        return row;
    }

    private GradientDrawable box(int fill, int stroke, int radius) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(fill);
        g.setStroke(dp(1), stroke);
        g.setCornerRadius(dp(radius));
        return g;
    }

    private Button primary(String s) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setTextSize(16);
        b.setTextColor(0xFF02101A);
        b.setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD));
        GradientDrawable g = new GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT, new int[]{BLUE, CYAN});
        g.setCornerRadius(dp(14));
        b.setBackground(g);
        b.setStateListAnimator(null);
        return b;
    }

    private Button ghost(String s) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setTextSize(15);
        b.setTextColor(TEXT);
        b.setBackground(box(Color.TRANSPARENT, LINE, 14));
        b.setStateListAnimator(null);
        return b;
    }
}
