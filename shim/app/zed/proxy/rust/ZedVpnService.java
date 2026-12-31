package app.zed.proxy.rust;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.net.VpnService;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.util.Log;

import app.zed.proxy.Core;

/**
 * Minimal Java shim: Android requires a Java/Kotlin VpnService subclass.
 * This is a straight port of upstream ZedVpnService.kt — it owns the TUN
 * interface and hands the fd to the Rust core (tun2proxy + zed engine).
 * zed's own traffic is excluded from the VPN, so it never loops.
 * All UI/state/settings logic is Rust (rust-ui/).
 */
public class ZedVpnService extends VpnService {
    public static final String ACTION_START = "app.zed.proxy.rust.START";
    public static final String ACTION_STOP = "app.zed.proxy.rust.STOP";
    public static final String EXTRA_SNI = "sni";
    static final int MTU = 1500;
    // Keep in sync with VPN_ADDR / VPN_DNS in android/rust/src/vpn.rs.
    static final String VPN_ADDR = "10.215.173.1";
    static final String VPN_DNS = "10.215.173.2";
    private static final String CHANNEL = "zed";
    private static final int NOTIF_ID = 1;

    public static volatile boolean starting = false;
    public static volatile String lastError = "";

    private ParcelFileDescriptor tun;
    private final Object lock = new Object();
    private boolean active = false;
    // v12 Stop->Start race guards: every accepted START bumps the
    // generation; a delayed shutdown from an older generation must
    // not nativeStop/stopSelf the newer tunnel, and stopSelf uses
    // the startId so a newer start command keeps the service up.
    private static volatile int currentGen = 0;
    private int myGen = 0;
    private int myStartId = -1;
    private boolean shutdownDone = false;

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            Log.i("zed", "STOP received");
            if (myStartId < 0) myStartId = startId;
            shutdownAsync();
            return START_NOT_STICKY;
        }
        synchronized (lock) {
            if (active) {
                // Already running/starting: refresh the foreground
                // notification (a startForegroundService caller
                // still needs startForeground called promptly) and
                // do not start a second tunnel.
                Log.i("zed", "START ignored: already active");
                goForeground();
                return START_NOT_STICKY;
            }
        }
        if (!goForeground()) {
            // Started via startForegroundService but cannot go
            // foreground: continuing would get the process killed
            // with ForegroundServiceDidNotStartInTimeException.
            // Fail visibly instead (v11 swallowed this).
            lastError = "Could not start foreground service";
            Log.e("zed", lastError);
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        synchronized (lock) {
            if (active) return START_NOT_STICKY;
            active = true;
            shutdownDone = false;
            myGen = ++currentGen;
            myStartId = startId;
        }
        String sni = intent != null ? intent.getStringExtra(EXTRA_SNI) : null;
        if (sni == null) sni = "google.com";
        starting = true;
        lastError = "";
        Log.i("zed", "START gen=" + myGen + " sni=" + sni);
        final String s = sni;
        new Thread(() -> startTunnel(s), "zed-start").start();
        return START_NOT_STICKY;
    }

    private void startTunnel(String sni) {
        try {
            Builder builder = new Builder()
                    .setSession("zed")
                    .setMtu(MTU)
                    .addAddress(VPN_ADDR, 30)
                    .addRoute("0.0.0.0", 0)
                    .addDnsServer(VPN_DNS);
            try {
                builder.addDisallowedApplication(getPackageName());
            } catch (PackageManager.NameNotFoundException e) {
                fail("cannot exclude zed from its own VPN");
                return;
            }
            if (Build.VERSION.SDK_INT >= 29) builder.setMetered(false);
            ParcelFileDescriptor pfd = builder.establish();
            if (pfd == null) {
                fail("VPN permission was not granted");
                return;
            }
            synchronized (lock) {
                if (!active) {
                    // Stop arrived while establishing: do not bring
                    // the tunnel up behind the user's back.
                    Log.i("zed", "stopped while establishing; closing TUN");
                    try { pfd.close(); } catch (Throwable t) {
                        Log.w("zed", "TUN close failed: " + t);
                    }
                    starting = false;
                    return;
                }
                tun = pfd;
            }
            String err = Core.nativeStart(pfd.getFd(), MTU, sni, getFilesDir().getAbsolutePath());
            if (!err.isEmpty()) {
                fail(err);
                return;
            }
            synchronized (lock) {
                if (!active) {
                    // Stopped during nativeStart: shut it back down
                    // instead of leaving a running tunnel with no UI.
                    Log.i("zed", "stopped during nativeStart; stopping core");
                    try { Core.nativeStop(); } catch (Throwable t) {
                        Log.w("zed", "nativeStop failed: " + t);
                    }
                    starting = false;
                    return;
                }
            }
            starting = false;
            Log.i("zed", "tunnel started gen=" + myGen);
            watch();
        } catch (Throwable t) {
            Log.e("zed", "start failed", t);
            fail(t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName());
        }
    }

    /** If the native side stops on its own (VPN taken over), clean up. */
    private void watch() {
        Thread t = new Thread(() -> {
            while (true) {
                try {
                    Thread.sleep(2000);
                } catch (InterruptedException e) {
                    return;
                }
                synchronized (lock) {
                    if (!active) return;
                }
                if (Core.nativeIsRunning() == 0) {
                    // Died on its own (revoked / taken over / core
                    // error): surface it, do not silently flip the
                    // UI to Disconnected (v11 did).
                    synchronized (lock) {
                        if (!active) return;
                    }
                    if (lastError.isEmpty()) {
                        lastError = "Tunnel stopped unexpectedly. Tap Start to reconnect.";
                    }
                    Log.e("zed", "native tunnel stopped on its own");
                    shutdown();
                    return;
                }
            }
        }, "zed-watch");
        t.setDaemon(true);
        t.start();
    }

    private void fail(String msg) {
        lastError = msg;
        Log.e("zed", msg);
        shutdown();
    }

    private void shutdownAsync() {
        new Thread(this::shutdown, "zed-stop").start();
    }

    private void shutdown() {
        ParcelFileDescriptor pfd;
        int gen;
        int startId;
        synchronized (lock) {
            if (shutdownDone) return;
            shutdownDone = true;
            active = false;
            pfd = tun;
            tun = null;
            gen = myGen;
            startId = myStartId;
        }
        // A newer START superseded this shutdown (Stop tapped,
        // then Start before this thread ran): do not stop the new
        // tunnel or clear its state. stopSelf(startId) below is
        // likewise a no-op if a newer start command arrived.
        boolean superseded = gen != 0 && gen != currentGen;
        Log.i("zed", "shutdown gen=" + gen + " superseded=" + superseded);
        if (!superseded) {
            // Even a STOP that created the service just to stop it
            // must end here, not leave an empty service running
            // (v6 returned early when nothing was active).
            try {
                Core.nativeStop();
            } catch (Throwable t) {
                Log.w("zed", "nativeStop failed: " + t);
            }
            try {
                if (pfd != null) pfd.close();
            } catch (Throwable t) {
                Log.w("zed", "TUN close failed: " + t);
            }
            if (gen == 0 || gen == currentGen) starting = false;
            try {
                stopForeground(true);
            } catch (Throwable t) {
                Log.w("zed", "stopForeground failed: " + t);
            }
        }
        if (startId >= 0) {
            stopSelf(startId);
        } else {
            stopSelf();
        }
    }

    @Override
    public void onRevoke() {
        // Another VPN took over, or the user disconnected zed in
        // system settings. Surface it in the UI status instead of
        // silently flipping to Disconnected.
        Log.i("zed", "VPN revoked by system");
        if (lastError.isEmpty()) {
            lastError = "VPN was turned off by the system or another VPN app";
        }
        shutdownAsync();
    }

    @Override
    public void onDestroy() {
        shutdownAsync();
        super.onDestroy();
    }

    private boolean goForeground() {
        try {
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (Build.VERSION.SDK_INT >= 26) {
                nm.createNotificationChannel(
                        new NotificationChannel(CHANNEL, "zed", NotificationManager.IMPORTANCE_LOW));
            }
            Intent openIntent = new Intent(Intent.ACTION_MAIN);
            openIntent.addCategory(Intent.CATEGORY_LAUNCHER);
            openIntent.setClassName(getPackageName(), "android.app.NativeActivity");
            openIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                    | Intent.FLAG_ACTIVITY_CLEAR_TOP
                    | Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent open = PendingIntent.getActivity(
                    this, 0, openIntent, PendingIntent.FLAG_IMMUTABLE);
            PendingIntent stop = PendingIntent.getService(
                    this, 1, new Intent(this, ZedVpnService.class).setAction(ACTION_STOP),
                    PendingIntent.FLAG_IMMUTABLE);
            Notification.Builder b = Build.VERSION.SDK_INT >= 26
                    ? new Notification.Builder(this, CHANNEL)
                    : new Notification.Builder(this);
            Notification n = b.setSmallIcon(android.R.drawable.ic_lock_lock)
                    .setContentTitle("zed VPN is on")
                    .setContentIntent(open)
                    .setOngoing(true)
                    .addAction(android.R.drawable.ic_menu_close_clear_cancel, "Stop", stop)
                    .build();
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
            } else {
                startForeground(NOTIF_ID, n);
            }
            Log.i("zed", "foreground notification up");
            return true;
        } catch (Throwable t) {
            Log.e("zed", "startForeground failed", t);
            return false;
        }
    }
}
