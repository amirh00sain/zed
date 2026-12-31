package app.zed.proxy.rust;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.MediaStore;
import android.provider.Settings;
import android.util.Log;
import android.security.KeyChain;
import android.content.res.Configuration;
import android.database.Cursor;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Toast;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.OutputStream;
import java.nio.file.Files;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;

import app.zed.proxy.Core;

/**
 * Minimal Java shim, called from Rust via JNI (rust-ui/src/android.rs).
 * Only platform pieces Rust cannot do itself: starting the VpnService
 * (via PermActivity for the permission result), CA install dialog +
 * Downloads save, clipboard, keyboard, opening links, and polling the
 * native core state. Logic mirrors upstream MainActivity.kt.
 */
public final class Bridge {
    private static Context appContext;

    // ------------------------------------------------------------ text input
    //
    // NativeActivity has no InputConnection/EditText, so the soft
    // keyboard's committed text never reached Rust as key events
    // (only hardware KeyEvents did) and the SNI could not be
    // changed on a phone. The fix is an EditText hosted in the
    // decor view for the duration of an edit session: it
    // owns focus + the InputConnection, a TextWatcher records the
    // latest text, and Rust polls it (only while a session is
    // active; pollTextInput is a lock + compare + interned "" when
    // unchanged, so it costs nothing per frame).
    //
    // v12: the EditText is real-sized (match-parent x 48dp at the
    // bottom, VISIBLE, alpha 1, transparent text/background, touch
    // pass-through). v11's 1x1 alpha-0 view is exactly the shape
    // some IMEs (MIUI/Gboard on Carter's Redmi Note 13) refuse to
    // attach an InputConnection / show for. Show is retried at
    // +120ms/+350ms with SHOW_FORCED first, and a total failure
    // toasts instead of failing silently. Logcat tag "zed-sni".
    //
    // There is deliberately no "keyboard shown" flag: the old
    // toggleSoftInput + flag desynced whenever the user dismissed
    // the IME with Back/gesture, after which re-tapping the field
    // did nothing. beginTextInput always (re)focuses and explicitly
    // shows the IME; hideKeyboard always resets the session.
    public static final int KIND_SNI = 0;
    public static final int KIND_SEARCH = 1;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final Object TEXT_LOCK = new Object();
    // Guarded by TEXT_LOCK; written on the UI thread (watcher /
    // editor action / begin / hide), read by pollTextInput on the
    // Rust native thread.
    private static boolean textSessionActive = false;
    private static String latestText = "";
    private static long textVersion = 0;
    private static long lastPolledVersion = 0;
    private static boolean donePending = false;
    // UI thread only.
    private static EditText textInput;
    private static int textKind = -1;
    // UI thread only. Bumped on every begin/hide so delayed IME
    // show retries from a dead session cannot resurrect it.
    private static int textSessionGen = 0;
    private static boolean imeShowSucceeded = false;
    // Last caInstalled() value logged, so the 3s poll cache does
    // not spam logcat; changes (and the first check) are logged.
    private static Boolean lastLoggedCaInstalled = null;
    private static boolean applyingProgrammaticText = false;
    // caInstalled() parses the CA and enumerates AndroidCAStore;
    // pollState runs twice a second, so cache it briefly.
    private static long caCacheAt = 0;
    private static boolean caCacheValue = false;

    private Bridge() {
    }

    public static void init(Activity activity) {
        appContext = activity.getApplicationContext();
    }

    /**
     * Every Bridge entry point may be called from the Rust native
     * thread (no Looper). Dialogs, toasts, clipboard, activity
     * starts and all view/IME work must run on the UI thread;
     * posting (never blocking the caller) also keeps keyboard
     * open/close off the render loop's critical path. Heavy work
     * (CA file/native calls) stays on the calling thread; only the
     * UI piece is posted. Posts from one thread run FIFO, so a
     * begin/hide pair can never reorder.
     */
    private static void onUi(Runnable r) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            r.run();
        } else {
            MAIN.post(r);
        }
    }

    private static void toast(Context context, String message) {
        // App context: a toast posted just before the activity is
        // destroyed must not die with a BadTokenException.
        Context c = appContext != null ? appContext : context;
        onUi(() -> Toast.makeText(c, message, Toast.LENGTH_LONG).show());
    }

    /** First-run theme: follow the system night mode. */
    public static boolean nightMode(Activity activity) {
        int mode = activity.getResources().getConfiguration().uiMode
                & Configuration.UI_MODE_NIGHT_MASK;
        return mode != Configuration.UI_MODE_NIGHT_NO;
    }

    // ------------------------------------------------------------ start/stop

    public static void startVpn(Activity activity, String sni) {
        // A fresh attempt clears the previous failure, so the UI's
        // pending-start state is not cancelled by a stale error.
        ZedVpnService.lastError = "";
        String ca = Core.nativeEnsureCa(activity.getFilesDir().getAbsolutePath());
        if (ca.startsWith("ERROR")) {
            toast(activity, ca);
            ZedVpnService.lastError = ca;
            return;
        }
        if (!caInstalled()) {
            onUi(() -> {
                if (activity.isFinishing() || activity.isDestroyed()) {
                    ZedVpnService.lastError = "Start cancelled";
                    return;
                }
                new AlertDialog.Builder(activity)
                        .setTitle("Certificate not installed")
                        .setMessage("Without it HTTPS sites will show errors in your browser. Install it first?")
                        .setPositiveButton("Install now", (d, w) -> {
                            // v12: leaving for the installer must not
                            // leave the UI stuck in "Connecting..."
                            // (pending_start + empty error). Surface
                            // the next step; Start works again after.
                            ZedVpnService.lastError =
                                    "Install the certificate, then tap Start again";
                            installCa(activity);
                        })
                        .setNegativeButton("Continue anyway", (d, w) -> askVpn(activity, sni))
                        .setOnCancelListener(d -> {
                            // Back/outside dismiss used to strand the
                            // UI in Starting forever.
                            Log.i("zed-ca", "CA-not-installed dialog dismissed");
                            ZedVpnService.lastError =
                                    "Start cancelled: certificate not installed";
                        })
                        .show();
            });
        } else {
            askVpn(activity, sni);
        }
    }

    private static void askVpn(Activity activity, String sni) {
        try {
            Intent i = new Intent(activity, PermActivity.class);
            i.putExtra(ZedVpnService.EXTRA_SNI, sni);
            activity.startActivity(i);
            Log.i("zed-ca", "PermActivity launched for VPN consent");
        } catch (Throwable t) {
            Log.i("zed-ca", "askVpn failed: " + t);
            ZedVpnService.lastError = "Could not open VPN permission: " + t.getMessage();
            toast(activity, ZedVpnService.lastError);
        }
    }

    public static void stopVpn(Activity activity) {
        try {
            activity.startService(new Intent(activity, ZedVpnService.class)
                    .setAction(ZedVpnService.ACTION_STOP));
            Log.i("zed-ca", "STOP sent to ZedVpnService");
        } catch (Throwable t) {
            // e.g. background-start restriction: never crash, and
            // say so instead of pretending it stopped.
            Log.i("zed-ca", "stopVpn failed: " + t);
            toast(activity, "Could not send Stop: " + t.getMessage()
                    + ". Use the notification Stop or system VPN settings.");
        }
    }

    // ------------------------------------------------------------ certificate

    private static File caFile() {
        if (appContext == null) return null;
        String p = Core.nativeEnsureCa(appContext.getFilesDir().getAbsolutePath());
        return p.startsWith("ERROR") ? null : new File(p);
    }

    public static boolean caInstalled() {
        long now = System.currentTimeMillis();
        if (now - caCacheAt < 3000) return caCacheValue;
        boolean value = caInstalledUncached();
        caCacheAt = now;
        caCacheValue = value;
        return value;
    }

    private static X509Certificate loadOurCa() throws Exception {
        File f = caFile();
        if (f == null) throw new IllegalStateException("nativeEnsureCa failed");
        byte[] pem = Files.readAllBytes(f.toPath());
        return (X509Certificate) CertificateFactory.getInstance("X.509")
                .generateCertificate(new ByteArrayInputStream(pem));
    }

    private static boolean caInstalledUncached() {
        try {
            X509Certificate ours = loadOurCa();
            KeyStore ks = KeyStore.getInstance("AndroidCAStore");
            ks.load(null);
            java.util.Enumeration<String> aliases = ks.aliases();
            boolean found = false;
            while (aliases.hasMoreElements()) {
                java.security.cert.Certificate c = ks.getCertificate(aliases.nextElement());
                if (c instanceof X509Certificate
                        && java.util.Arrays.equals(((X509Certificate) c).getEncoded(), ours.getEncoded())) {
                    found = true;
                    break;
                }
            }
            if (lastLoggedCaInstalled == null || lastLoggedCaInstalled != found) {
                lastLoggedCaInstalled = found;
                Log.i("zed-ca", "caInstalled=" + found + " subject="
                        + ours.getSubjectX500Principal().getName());
            }
            return found;
        } catch (Throwable t) {
            Log.i("zed-ca", "caInstalled check failed: " + t);
            return false;
        }
    }

    /**
     * v12 multi-path CA install. v11 (mirroring upstream/Kotlin)
     * only offered the system installer below API 30 and otherwise
     * saved zed-ca.crt to Downloads + opened ACTION_SECURITY_SETTINGS
     * with stock-Android instructions — on MIUI (Carter's Redmi
     * Note 13) that settings path does not exist under those names,
     * so the install dead-ended. It also passed PEM bytes to
     * KeyChain, which expects DER. Now the user picks:
     *   Install now        -> KeyChain installer, DER, all APIs
     *   Save + Settings    -> Downloads file + security settings,
     *                         with BOTH stock and MIUI paths
     *   Cancel
     * Every step logs (tag "zed-ca") and failures toast; nothing
     * is swallowed silently.
     */
    public static void installCa(Activity activity) {
        caCacheAt = 0; // force a fresh check below and on next poll
        lastLoggedCaInstalled = null;
        Log.i("zed-ca", "installCa tapped, sdk=" + Build.VERSION.SDK_INT);
        if (caInstalled()) {
            toast(activity, "Certificate already installed");
            return;
        }
        final byte[] pem;
        final byte[] der;
        try {
            File f = caFile();
            if (f == null) {
                Log.i("zed-ca", "caFile null (nativeEnsureCa error)");
                toast(activity, "CA error: could not create the certificate");
                return;
            }
            pem = Files.readAllBytes(f.toPath());
            X509Certificate cert = (X509Certificate) CertificateFactory.getInstance("X.509")
                    .generateCertificate(new ByteArrayInputStream(pem));
            der = cert.getEncoded();
            Log.i("zed-ca", "CA ready subject=" + cert.getSubjectX500Principal().getName()
                    + " pem=" + pem.length + "B der=" + der.length + "B file=" + f.getAbsolutePath());
        } catch (Throwable t) {
            Log.i("zed-ca", "CA load failed: " + t);
            toast(activity, "CA error: " + t.getMessage());
            return;
        }
        onUi(() -> {
            if (activity.isFinishing() || activity.isDestroyed()) {
                Log.i("zed-ca", "install dialog skipped: activity finishing/destroyed");
                return;
            }
            new AlertDialog.Builder(activity)
                .setTitle("Install the certificate")
                .setMessage("Android needs you to install zed's certificate yourself "
                        + "(confirm the warning and your screen lock).\n\n"
                        + "\"Install now\" opens the system certificate installer directly.\n\n"
                        + "If that does not work, \"Save + Settings\" saves zed-ca.crt in "
                        + "Downloads and opens Settings, where you pick it:\n"
                        + "• Stock Android: Security > Encryption & credentials > "
                        + "Install a certificate > CA certificate > zed-ca.crt\n"
                        + "• Xiaomi/MIUI: Passwords & security > Privacy > "
                        + "More security settings > Install from storage "
                        + "(or Encryption & credentials > Install a certificate) > zed-ca.crt\n\n"
                        + "Browsers such as Chrome trust it. Most other apps ignore user "
                        + "certificates; zed lets those apps connect directly.")
                .setPositiveButton("Install now", (d, w) -> installViaKeyChain(activity, der, pem))
                .setNeutralButton("Save + Settings", (d, w) -> saveAndOpenSettings(activity, pem))
                .setNegativeButton("Cancel", (d, w) -> Log.i("zed-ca", "install dialog cancelled"))
                .show();
        });
    }

    /** Direct system installer on every API level, DER bytes. */
    private static void installViaKeyChain(Activity activity, byte[] der, byte[] pem) {
        try {
            Intent i = KeyChain.createInstallIntent()
                    .putExtra(KeyChain.EXTRA_CERTIFICATE, der)
                    .putExtra(KeyChain.EXTRA_NAME, "zed");
            Log.i("zed-ca", "starting KeyChain install intent (DER " + der.length + "B)");
            activity.startActivity(i);
            Log.i("zed-ca", "KeyChain install intent started");
        } catch (Throwable t) {
            Log.i("zed-ca", "KeyChain install failed: " + t + " — trying ACTION_VIEW fallback");
            toast(activity, "Direct installer failed (" + t.getMessage()
                    + "), trying to open the certificate file");
            openCertFile(activity, pem);
        }
    }

    /** Fallback: hand the saved .crt to whatever app installs certs. */
    private static void openCertFile(Activity activity, byte[] pem) {
        Uri uri = saveToDownloads(activity, pem);
        if (uri == null) {
            Log.i("zed-ca", "ACTION_VIEW fallback: no saved file to open");
            toast(activity, "Could not save zed-ca.crt. Use \"Save + Settings\" "
                    + "and install it from Settings.");
            return;
        }
        try {
            Intent i = new Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/x-x509-ca-cert")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            Log.i("zed-ca", "starting ACTION_VIEW for " + uri);
            activity.startActivity(i);
            Log.i("zed-ca", "ACTION_VIEW started");
        } catch (Throwable t) {
            Log.i("zed-ca", "ACTION_VIEW failed: " + t);
            toast(activity, "No app could open the certificate (" + t.getMessage()
                    + "). zed-ca.crt is in Downloads — install it from Settings: "
                    + "stock: Security > Encryption & credentials; "
                    + "MIUI: Passwords & security > Privacy > More security settings "
                    + "> Install from storage.");
        }
    }

    private static void saveAndOpenSettings(Activity activity, byte[] pem) {
        Uri uri = saveToDownloads(activity, pem);
        if (uri != null) {
            toast(activity, "Saved zed-ca.crt in Downloads. In Settings choose it: "
                    + "stock: Security > Encryption & credentials > Install a certificate "
                    + "> CA certificate. MIUI: Passwords & security > Privacy > "
                    + "More security settings > Install from storage.");
        } else {
            toast(activity, "Could not save zed-ca.crt to Downloads. Opening Settings anyway.");
        }
        try {
            Log.i("zed-ca", "opening ACTION_SECURITY_SETTINGS");
            activity.startActivity(new Intent(Settings.ACTION_SECURITY_SETTINGS));
        } catch (Throwable t) {
            Log.i("zed-ca", "ACTION_SECURITY_SETTINGS failed: " + t);
            toast(activity, "Could not open Settings (" + t.getMessage()
                    + "). Open Settings yourself and install zed-ca.crt from Downloads.");
        }
    }

    /**
     * Save zed-ca.crt to Downloads, replacing only our own earlier
     * copies (exact name + "zed-ca (N).crt" variants MediaStore
     * created for us — never other files that merely start with
     * zed-ca). IS_PENDING 1 while writing, 0 when done, then the
     * stored size is verified against the PEM length. Returns the
     * content Uri, or null (already logged + toasted) on failure.
     */
    private static Uri saveToDownloads(Context context, byte[] pem) {
        if (Build.VERSION.SDK_INT < 29) {
            Log.i("zed-ca", "saveToDownloads: API " + Build.VERSION.SDK_INT
                    + " has no MediaStore Downloads insert");
            toast(context, "This Android version cannot save to Downloads from the app. "
                    + "Use \"Install now\" instead.");
            return null;
        }
        try {
            int deleted = 0;
            try (Cursor c = context.getContentResolver().query(
                    MediaStore.Downloads.EXTERNAL_CONTENT_URI,
                    new String[]{MediaStore.Downloads._ID, MediaStore.Downloads.DISPLAY_NAME},
                    MediaStore.Downloads.DISPLAY_NAME + " LIKE ?",
                    new String[]{"zed-ca%.crt"}, null)) {
                if (c != null) {
                    while (c.moveToNext()) {
                        String name = c.getString(1);
                        if (name == null || !name.matches("zed-ca( \\(\\d+\\))?\\.crt")) {
                            Log.i("zed-ca", "keeping foreign Downloads file " + name);
                            continue;
                        }
                        deleted += context.getContentResolver().delete(
                                android.content.ContentUris.withAppendedId(
                                        MediaStore.Downloads.EXTERNAL_CONTENT_URI, c.getLong(0)),
                                null, null);
                    }
                }
            } catch (Throwable t) {
                Log.i("zed-ca", "Downloads cleanup query failed: " + t);
            }
            Log.i("zed-ca", "removed " + deleted + " earlier zed-ca copy/copies from Downloads");

            ContentValues values = new ContentValues();
            values.put(MediaStore.Downloads.DISPLAY_NAME, "zed-ca.crt");
            values.put(MediaStore.Downloads.MIME_TYPE, "application/x-x509-ca-cert");
            values.put(MediaStore.Downloads.RELATIVE_PATH, "Download");
            values.put(MediaStore.Downloads.IS_PENDING, 1);
            Uri uri = context.getContentResolver()
                    .insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
            if (uri == null) {
                Log.i("zed-ca", "MediaStore insert returned null");
                toast(context, "Could not save to Downloads (insert failed)");
                return null;
            }
            try (OutputStream out = context.getContentResolver().openOutputStream(uri, "w")) {
                if (out == null) {
                    Log.i("zed-ca", "openOutputStream null for " + uri);
                    toast(context, "Could not save to Downloads (no output stream)");
                    return null;
                }
                out.write(pem);
                out.flush();
            }
            ContentValues done = new ContentValues();
            done.put(MediaStore.Downloads.IS_PENDING, 0);
            context.getContentResolver().update(uri, done, null, null);

            long size = -1;
            String name = null;
            try (Cursor c = context.getContentResolver().query(
                    uri, new String[]{MediaStore.Downloads.SIZE, MediaStore.Downloads.DISPLAY_NAME},
                    null, null, null)) {
                if (c != null && c.moveToFirst()) {
                    size = c.getLong(0);
                    name = c.getString(1);
                }
            }
            Log.i("zed-ca", "saved " + name + " uri=" + uri + " size=" + size
                    + " expected=" + pem.length);
            if (size != pem.length) {
                toast(context, "Saved certificate looks incomplete (" + size + " of "
                        + pem.length + " bytes). Try again.");
                return null;
            }
            return uri;
        } catch (Throwable t) {
            Log.i("zed-ca", "saveToDownloads failed: " + t);
            toast(context, "Could not save to Downloads: " + t.getMessage());
            return null;
        }
    }

    // ------------------------------------------------------------ misc platform

    /** "running|starting|ca|error\n<new log lines>" — polled by Rust. */
    public static String pollState() {
        int running = 0;
        String log = "";
        try {
            running = Core.nativeIsRunning();
            log = Core.nativeDrainLog();
        } catch (Throwable t) {
            Log.i("zed-ca", "pollState core call failed: " + t);
        }
        String error = ZedVpnService.lastError == null ? "" : ZedVpnService.lastError.replace('\n', ' ');
        return running + "|" + (ZedVpnService.starting ? 1 : 0) + "|"
                + (caInstalled() ? 1 : 0) + "|" + error + "\n" + log;
    }

    public static void copyText(Activity activity, String text) {
        onUi(() -> {
            ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("zed", text));
        });
    }

    public static void openUrl(Activity activity, String url) {
        onUi(() -> {
            try {
                activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (Throwable t) {
                toast(activity, "Could not open " + url);
            }
        });
    }

    /**
     * Start or restart a text-input session seeded with the field's
     * current text. Called on every field tap, including re-taps
     * after the user dismissed the IME, so it must unconditionally
     * focus + show. Non-blocking: all view/IME work is posted to
     * the UI thread.
     */
    public static void beginTextInput(Activity activity, String initialText, int kind) {
        if (activity == null) return;
        final String initial = initialText == null ? "" : initialText;
        onUi(() -> beginTextInputOnUi(activity, initial, kind));
    }

    private static void beginTextInputOnUi(Activity activity, String initial, int kind) {
        try {
            if (activity.isFinishing() || activity.isDestroyed()) {
                Log.i("zed-sni", "begin ignored: activity finishing/destroyed");
                return;
            }
            EditText edit = ensureTextInput(activity);
            if (edit == null) {
                Log.i("zed-sni", "begin failed: no EditText (no decor view?)");
                toast(activity, "Keyboard could not open. Tap the field again.");
                return;
            }
            final int gen = ++textSessionGen;
            imeShowSucceeded = false;
            boolean kindChanged = kind != textKind;
            textKind = kind;
            if (kind == KIND_SNI) {
                // Hostname entry: URI keyboard, no suggestions /
                // autocorrect rewriting the host, Done action.
                edit.setInputType(InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_VARIATION_URI
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
                edit.setImeOptions(EditorInfo.IME_ACTION_DONE
                        | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                        | EditorInfo.IME_FLAG_NO_FULLSCREEN);
            } else {
                edit.setInputType(InputType.TYPE_CLASS_TEXT);
                edit.setImeOptions(EditorInfo.IME_ACTION_SEARCH
                        | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                        | EditorInfo.IME_FLAG_NO_FULLSCREEN);
            }
            applyingProgrammaticText = true;
            try {
                edit.setText(initial);
                edit.setSelection(edit.length());
            } finally {
                applyingProgrammaticText = false;
            }
            synchronized (TEXT_LOCK) {
                latestText = initial;
                donePending = false;
                textSessionActive = true;
                // Baseline: the seed text is not a user edit, so the
                // first poll must not echo it back to Rust.
                textVersion++;
                lastPolledVersion = textVersion;
            }
            edit.setVisibility(View.VISIBLE);
            boolean focused = edit.requestFocus();
            InputMethodManager imm = (InputMethodManager)
                    activity.getSystemService(Context.INPUT_METHOD_SERVICE);
            Log.i("zed-sni", "begin kind=" + kind + " gen=" + gen
                    + " initialLen=" + initial.length()
                    + " kindChanged=" + kindChanged
                    + " attached=" + edit.isAttachedToWindow()
                    + " visible=" + (edit.getVisibility() == View.VISIBLE)
                    + " focus=" + focused + " hasFocus=" + edit.hasFocus()
                    + " size=" + edit.getWidth() + "x" + edit.getHeight());
            if (imm == null) {
                Log.i("zed-sni", "begin failed: no InputMethodManager");
                toast(activity, "Keyboard could not open (no input method).");
                return;
            }
            if (kindChanged) {
                // IME may already be up with the other field's type.
                imm.restartInput(edit);
                Log.i("zed-sni", "restartInput for kind change");
            }
            showIme(activity, edit, imm, gen, 0);
            // Retries: focus/attach may not have settled on the tap
            // frame (the v11 single post() was not enough on MIUI).
            edit.postDelayed(() -> retryShowIme(activity, edit, imm, gen, 120), 120);
            edit.postDelayed(() -> retryShowIme(activity, edit, imm, gen, 350), 350);
        } catch (Throwable t) {
            // Never crash the app for the IME bridge, but never fail
            // silently either (v11 swallowed this).
            Log.i("zed-sni", "beginTextInput failed: " + t);
            toast(activity, "Keyboard could not open: " + t.getMessage());
        }
    }

    private static void retryShowIme(Activity activity, EditText edit,
                                     InputMethodManager imm, int gen, int delayMs) {
        try {
            synchronized (TEXT_LOCK) {
                if (!textSessionActive || textInput != edit || gen != textSessionGen) {
                    Log.i("zed-sni", "retry +" + delayMs + "ms skipped (session ended)");
                    return;
                }
            }
            if (imeShowSucceeded && edit.hasFocus()) {
                Log.i("zed-sni", "retry +" + delayMs + "ms not needed (IME already shown)");
                return;
            }
            boolean focused = edit.requestFocus();
            Log.i("zed-sni", "retry +" + delayMs + "ms focus=" + focused
                    + " hasFocus=" + edit.hasFocus()
                    + " attached=" + edit.isAttachedToWindow());
            showIme(activity, edit, imm, gen, delayMs);
            if (delayMs >= 350 && !imeShowSucceeded) {
                Log.i("zed-sni", "IME show failed on every attempt (gen=" + gen + ")");
                toast(activity, "Keyboard did not open. Tap the SNI field again.");
            }
        } catch (Throwable t) {
            Log.i("zed-sni", "retry +" + delayMs + "ms failed: " + t);
        }
    }

    private static void showIme(Activity activity, EditText edit,
                                InputMethodManager imm, int gen, int delayMs) {
        // Explicit show on a user tap. SHOW_FORCED first: implicit
        // (and even plain explicit) requests may be ignored after
        // the user previously hid the keyboard or on MIUI, which
        // is exactly the reported "tap does nothing". Fall back
        // to flags 0 if forced is refused.
        boolean shown = imm.showSoftInput(edit, InputMethodManager.SHOW_FORCED);
        Log.i("zed-sni", "showSoftInput SHOW_FORCED +" + delayMs + "ms -> " + shown
                + " gen=" + gen);
        if (!shown) {
            shown = imm.showSoftInput(edit, 0);
            Log.i("zed-sni", "showSoftInput flags=0 +" + delayMs + "ms -> " + shown
                    + " gen=" + gen);
        }
        if (shown) imeShowSucceeded = true;
    }

    /**
     * Create/reuse the EditText in the activity's decor view.
     * v12: real size (match-parent width x 48dp, bottom), VISIBLE,
     * alpha 1, transparent background/text/cursor — only the Rust
     * field is seen. Touches pass straight through
     * (onTouchEvent=false) so it can never eat navbar/Save taps,
     * and it is GONE whenever no session is active. UI thread only.
     */
    private static EditText ensureTextInput(Activity activity) {
        if (textInput != null && textInput.getContext() != activity) {
            // Activity was recreated; the old view belongs to a dead
            // window. Drop it and build a fresh one.
            ViewGroup oldParent = (ViewGroup) textInput.getParent();
            if (oldParent != null) oldParent.removeView(textInput);
            textInput = null;
            textKind = -1;
        }
        if (textInput == null) {
            EditText edit = new EditText(activity) {
                @Override
                public boolean onTouchEvent(MotionEvent event) {
                    return false; // Rust UI underneath owns all touches
                }
            };
            edit.setSingleLine(true);
            edit.setBackground(null);
            edit.setTextColor(0);
            edit.setHintTextColor(0);
            edit.setHighlightColor(0);
            edit.setCursorVisible(false);
            edit.setAlpha(1f);
            edit.setVisibility(View.VISIBLE);
            edit.setPadding(0, 0, 0, 0);
            edit.setFocusable(true);
            edit.setFocusableInTouchMode(true);
            edit.setClickable(false);
            edit.setLongClickable(false);
            edit.setSaveEnabled(false);
            edit.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            if (Build.VERSION.SDK_INT >= 26) {
                edit.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
            }
            edit.addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int a, int b, int c) { }
                @Override public void onTextChanged(CharSequence s, int a, int b, int c) { }
                @Override public void afterTextChanged(Editable s) {
                    if (applyingProgrammaticText) return;
                    synchronized (TEXT_LOCK) {
                        if (!textSessionActive) return;
                        latestText = s == null ? "" : s.toString();
                        textVersion++;
                        Log.i("zed-sni", "text version=" + textVersion
                                + " len=" + latestText.length());
                    }
                }
            });
            edit.setOnEditorActionListener((v, actionId, event) -> {
                boolean editorAction = actionId == EditorInfo.IME_ACTION_DONE
                        || actionId == EditorInfo.IME_ACTION_SEARCH;
                boolean enterKey = event != null
                        && event.getKeyCode() == KeyEvent.KEYCODE_ENTER;
                if (!editorAction && !enterKey) return false;
                if (event != null && event.getAction() != KeyEvent.ACTION_DOWN) {
                    return true; // consume Enter-up; Done already recorded
                }
                synchronized (TEXT_LOCK) {
                    if (!textSessionActive) return true;
                    CharSequence t = ((EditText) v).getText();
                    latestText = t == null ? "" : t.toString();
                    donePending = true;
                    textVersion++;
                    Log.i("zed-sni", "done action=" + actionId
                            + " version=" + textVersion + " len=" + latestText.length());
                }
                // Consume: Rust decides what Done means (save SNI /
                // drop keyboard) and calls hideKeyboard itself, so
                // an invalid SNI can keep the keyboard up.
                return true;
            });
            textInput = edit;
        }
        View decor = activity.getWindow() != null
                ? activity.getWindow().getDecorView() : null;
        if (!(decor instanceof ViewGroup)) {
            Log.i("zed-sni", "ensureTextInput: no decor ViewGroup");
            return null;
        }
        int heightPx = Math.round(48f * activity.getResources().getDisplayMetrics().density);
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, heightPx,
                Gravity.BOTTOM | Gravity.START);
        if (textInput.getParent() != decor) {
            ViewGroup oldParent = (ViewGroup) textInput.getParent();
            if (oldParent != null) oldParent.removeView(textInput);
            ((ViewGroup) decor).addView(textInput, lp);
            Log.i("zed-sni", "EditText added to decor, heightPx=" + heightPx);
        } else {
            textInput.setLayoutParams(lp);
        }
        textInput.setVisibility(View.VISIBLE);
        textInput.setAlpha(1f);
        return textInput;
    }

    /**
     * Consume-once text poll for Rust: "" when nothing changed
     * since the last poll (the per-frame common case — a lock, a
     * compare, and the interned empty string), otherwise
     * "version|done|text" with the text verbatim as the remainder,
     * so '|' and newlines inside it need no escaping (Rust splits
     * with splitn(3)). Rust only calls this while a session is
     * active, so idle cost is zero JNI calls, not just cheap ones.
     */
    public static String pollTextInput() {
        synchronized (TEXT_LOCK) {
            if (!textSessionActive) return "";
            if (textVersion == lastPolledVersion && !donePending) return "";
            lastPolledVersion = textVersion;
            boolean done = donePending;
            donePending = false;
            return textVersion + "|" + (done ? 1 : 0) + "|" + latestText;
        }
    }

    /**
     * End the session: hide the IME, drop focus, reset all session
     * state so the next beginTextInput always reopens. Posted to
     * the UI thread; FIFO with begin posts, so ordering is exact.
     */
    public static void hideKeyboard(Activity activity) {
        if (activity == null) return;
        onUi(() -> {
            synchronized (TEXT_LOCK) {
                textSessionActive = false;
                donePending = false;
                latestText = "";
                textVersion++;
                lastPolledVersion = textVersion;
            }
            textSessionGen++; // cancel pending show retries
            imeShowSucceeded = false;
            Log.i("zed-sni", "hideKeyboard gen=" + textSessionGen);
            try {
                InputMethodManager imm = (InputMethodManager)
                        activity.getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    android.os.IBinder token = null;
                    if (textInput != null) token = textInput.getWindowToken();
                    if (token == null && activity.getWindow() != null) {
                        token = activity.getWindow().getDecorView().getWindowToken();
                    }
                    if (token != null) {
                        boolean hidden = imm.hideSoftInputFromWindow(token, 0);
                        Log.i("zed-sni", "hideSoftInputFromWindow -> " + hidden);
                    }
                }
                if (textInput != null) {
                    textInput.clearFocus();
                    // Idle: GONE so the real-sized strip can never
                    // sit over the navbar between sessions. The
                    // next begin sets VISIBLE before focusing.
                    textInput.setVisibility(View.GONE);
                }
            } catch (Throwable t) {
                Log.i("zed-sni", "hideKeyboard failed: " + t);
            }
        });
    }
}
