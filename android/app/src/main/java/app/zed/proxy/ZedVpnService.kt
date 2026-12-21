package app.zed.proxy

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log

/**
 * Owns the TUN interface. The packets are handled by the Rust library (tun2proxy + zed engine).
 * zed's own traffic is excluded from the VPN (addDisallowedApplication), so it never loops.
 */
class ZedVpnService : VpnService() {
    companion object {
        const val ACTION_START = "app.zed.proxy.START"
        const val ACTION_STOP = "app.zed.proxy.STOP"
        const val EXTRA_SNI = "sni"
        const val MTU = 1500
        // Keep in sync with VPN_ADDR / VPN_DNS in android/rust/src/vpn.rs.
        const val VPN_ADDR = "10.215.173.1"
        const val VPN_DNS = "10.215.173.2"
        private const val CHANNEL = "zed"
        private const val NOTIF_ID = 1

        @Volatile var starting = false
        @Volatile var lastError = ""
    }

    private var tun: ParcelFileDescriptor? = null
    private val lock = Any()
    private var active = false

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            shutdownAsync()
            return START_NOT_STICKY
        }
        goForeground()
        synchronized(lock) {
            if (active) return START_NOT_STICKY
            active = true
        }
        val sni = intent?.getStringExtra(EXTRA_SNI)
            ?: getSharedPreferences("zed", MODE_PRIVATE).getString("sni", null)
            ?: "google.com"
        starting = true
        lastError = ""
        Thread({ startTunnel(sni) }, "zed-start").start()
        return START_NOT_STICKY
    }

    private fun startTunnel(sni: String) {
        try {
            val builder = Builder()
                .setSession("zed")
                .setMtu(MTU)
                .addAddress(VPN_ADDR, 30)
                .addRoute("0.0.0.0", 0)
                .addDnsServer(VPN_DNS)
            try {
                builder.addDisallowedApplication(packageName)
            } catch (e: PackageManager.NameNotFoundException) {
                fail("cannot exclude zed from its own VPN")
                return
            }
            if (Build.VERSION.SDK_INT >= 29) builder.setMetered(false)
            val pfd = builder.establish()
            if (pfd == null) {
                fail(S.vpnDenied)
                return
            }
            synchronized(lock) { tun = pfd }
            val err = Core.nativeStart(pfd.fd, MTU, sni, filesDir.absolutePath)
            if (err.isNotEmpty()) {
                fail(err)
                return
            }
            starting = false
            watch()
        } catch (t: Throwable) {
            Log.e("zed", "start failed", t)
            fail(t.message ?: t.javaClass.simpleName)
        }
    }

    /** If the native side stops on its own (for example the VPN was taken over), clean up. */
    private fun watch() {
        Thread({
            while (true) {
                Thread.sleep(2000)
                synchronized(lock) { if (!active) return@Thread }
                if (Core.nativeIsRunning() == 0) {
                    shutdown()
                    return@Thread
                }
            }
        }, "zed-watch").apply { isDaemon = true }.start()
    }

    private fun fail(msg: String) {
        lastError = msg
        Log.e("zed", msg)
        shutdown()
    }

    private fun shutdownAsync() {
        Thread({ shutdown() }, "zed-stop").start()
    }

    private fun shutdown() {
        var pfd: ParcelFileDescriptor? = null
        synchronized(lock) {
            if (!active && tun == null) return
            active = false
            pfd = tun
            tun = null
        }
        try { Core.nativeStop() } catch (_: Throwable) {}
        try { pfd?.close() } catch (_: Throwable) {}
        starting = false
        try { stopForeground(true) } catch (_: Throwable) {}
        stopSelf()
    }

    override fun onRevoke() {
        shutdownAsync()
    }

    override fun onDestroy() {
        shutdownAsync()
        super.onDestroy()
    }

    private fun goForeground() {
        try {
            val nm = getSystemService(NOTIFICATION_SERVICE) as NotificationManager
            if (Build.VERSION.SDK_INT >= 26) {
                nm.createNotificationChannel(NotificationChannel(CHANNEL, "zed", NotificationManager.IMPORTANCE_LOW))
            }
            val open = PendingIntent.getActivity(
                this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
            )
            val stop = PendingIntent.getService(
                this, 1, Intent(this, ZedVpnService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE,
            )
            @Suppress("DEPRECATION")
            val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL) else Notification.Builder(this)
            @Suppress("DEPRECATION")
            val n = b.setSmallIcon(android.R.drawable.ic_lock_lock)
                .setContentTitle(S.notifTitle)
                .setContentIntent(open)
                .setOngoing(true)
                .addAction(android.R.drawable.ic_menu_close_clear_cancel, S.notifStop, stop)
                .build()
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            } else {
                startForeground(NOTIF_ID, n)
            }
        } catch (t: Throwable) {
            // The VPN works without the notification; do not let this kill it.
            Log.w("zed", "no foreground notification: $t")
        }
    }
}
