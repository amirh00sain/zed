package app.zed.proxy

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.SystemClock
import android.text.util.Linkify
import android.widget.FrameLayout
import android.app.Activity
import android.app.AlertDialog
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Typeface
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.Settings
import android.security.KeyChain
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.io.ByteArrayInputStream
import java.io.File
import java.util.Locale
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate

class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var status: TextView
    private lateinit var startBtn: Button
    private lateinit var stopBtn: Button
    private lateinit var sniBox: EditText
    private lateinit var sniValue: TextView
    private lateinit var uptime: TextView
    private lateinit var caStatus: TextView
    private lateinit var recentView: TextView
    private lateinit var logView: TextView
    private val logText = StringBuilder()
    private var pendingSni = "google.com"
    private var dark = true
    private var tab = 0

    private val poll = object : Runnable {
        override fun run() {
            refresh()
            ui.postDelayed(this, 700)
        }
    }

    // Same palette as src/style.css: white/blue when light, black/red when dark.
    private fun c(light: String, night: String) = Color.parseColor(if (dark) night else light)
    private val bg get() = c("#ffffff", "#050506")
    private val side get() = c("#f3f8ff", "#0c0c0f")
    private val line get() = c("#d6e6ff", "#2e1b21")
    private val fg get() = c("#102a52", "#fafafa")
    private val muted get() = c("#4d6485", "#b4adb2")
    private val accent get() = c("#1565d8", "#e5243f")
    private val active get() = c("#e0edff", "#2b0d15")
    private val field get() = c("#f5f9ff", "#111114")

    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()

    private fun box(fill: Int, stroke: Int = fill) = GradientDrawable().apply {
        setColor(fill); setStroke(dp(1), stroke); cornerRadius = dp(8).toFloat()
    }

    private fun label(s: String, size: Float = 14f, color: Int = fg, bold: Boolean = false) = TextView(this).apply {
        text = s; textSize = size; setTextColor(color)
        if (bold) setTypeface(null, Typeface.BOLD)
    }

    private fun button(s: String, primary: Boolean = false, onClick: () -> Unit) = Button(this).apply {
        text = s; isAllCaps = false; stateListAnimator = null
        setTextColor(if (primary) Color.WHITE else fg)
        background = if (primary) box(accent) else box(bg, line)
        setPadding(dp(20), 0, dp(20), 0)
        setOnClickListener { onClick() }
    }

    private fun row(vararg views: View) = LinearLayout(this).apply {
        for (v in views) addView(v, LinearLayout.LayoutParams(-2, dp(44)).apply { marginEnd = dp(10) })
    }

    private fun divider() = View(this).apply { setBackgroundColor(line) }

    private fun LinearLayout.add(v: View, top: Int = 0) =
        addView(v, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(top) })

    /** One divider running edge to edge, then the content with side padding. */
    private fun LinearLayout.section(build: LinearLayout.() -> Unit) {
        addView(divider(), LinearLayout.LayoutParams(-1, dp(1)).apply { topMargin = dp(14) })
        add(column(12, 0).apply(build))
    }

    private fun column(top: Int, bottom: Int) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(20), dp(top), dp(20), dp(bottom))
    }

    private fun page(title: String, build: LinearLayout.() -> Unit): ScrollView {
        val col = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(20)) }
        col.add(column(18, 0).apply { add(label(title, 22f, bold = true)) })
        col.build()
        return ScrollView(this).apply { addView(col) }
    }

    private fun logBox() = label("", 11f).apply {
        typeface = Typeface.MONOSPACE
        setTextIsSelectable(true)
        background = box(field)
        setPadding(dp(12), dp(10), dp(12), dp(10))
        minHeight = dp(140)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        val prefs = getSharedPreferences("zed", MODE_PRIVATE)
        val night = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        dark = prefs.getBoolean("dark", night)
        setTheme(if (dark) android.R.style.Theme_DeviceDefault_NoActionBar else android.R.style.Theme_DeviceDefault_Light_NoActionBar)
        super.onCreate(savedInstanceState)
        tab = savedInstanceState?.getInt("tab") ?: 0

        window.statusBarColor = side
        window.navigationBarColor = if (Build.VERSION.SDK_INT >= 26) side else Color.BLACK
        if (!dark) {
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or
                (if (Build.VERSION.SDK_INT >= 26) View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR else 0)
        }

        sniBox = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setSingleLine()
            setText(prefs.getString("sni", "google.com"))
            setTextColor(fg)
            background = box(field, line)
            setPadding(dp(12), dp(10), dp(12), dp(10))
        }
        status = label("", color = muted)
        uptime = label("00:00:00", 15f)
        sniValue = label("", 15f)
        caStatus = label("", color = muted)
        recentView = logBox()
        logView = logBox()
        startBtn = button(S.start, true) { start() }
        stopBtn = button(S.stop) { stop() }

        val pages = listOf(
            page("Bypass") {
                add(column(6, 0).apply { add(status); add(row(startBtn, stopBtn), 14) })
                section {
                    add(label(S.uptime, 12f, muted)); add(uptime, 2)
                    add(label("SNI", 12f, muted), 10); add(sniValue, 2)
                }
                section { add(caStatus); add(row(button(S.installCa) { installCa() }), 10) }
                section { add(label(S.activity, 15f, accent, true)); add(recentView, 8) }
            },
            page("Connection") {
                section { add(label(S.sniLabel, color = muted)); add(sniBox, 8) }
            },
            page("Log") {
                add(column(12, 0).apply {
                    add(row(
                        button(S.copy) {
                            (getSystemService(CLIPBOARD_SERVICE) as ClipboardManager)
                                .setPrimaryClip(ClipData.newPlainText("zed", logText))
                        },
                        button(S.clear) { logText.clear(); logView.text = ""; recentView.text = "" },
                    ))
                    add(logView, 12)
                })
            },
            page("Help") { section { add(label(S.helpBody, color = muted)) } },
            page("About") {
                section {
                    add(label("Version " + packageManager.getPackageInfo(packageName, 0).versionName, color = muted))
                    add(label("amirh00sain (amir shayanfar)\nhttps://github.com/amirh00sain/zed\nhttps://t.me/amirh00sain\nhttps://daramet.com/spiderpanel").apply {
                        autoLinkMask = Linkify.WEB_URLS
                        text = text
                        setLinkTextColor(accent)
                    }, 10)
                }
            },
        )

        val header = LinearLayout(this).apply {
            setBackgroundColor(side)
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(20), 0, dp(12), 0)
            addView(label("zed", 17f, bold = true), LinearLayout.LayoutParams(0, -2, 1f))
            addView(button(if (dark) "Light" else "Dark") {
                prefs.edit().putBoolean("dark", !dark).apply()
                recreate()
            }, LinearLayout.LayoutParams(-2, dp(36)))
        }

        val host = FrameLayout(this)
        pages.forEach { host.addView(it) }

        val tabs = listOf("Bypass", "Connection", "Log", "Help", "About").map { label(it, 12f).apply { gravity = Gravity.CENTER; maxLines = 1 } }
        fun select(n: Int) {
            tab = n
            pages.forEachIndexed { i, p -> p.visibility = if (i == n) View.VISIBLE else View.GONE }
            tabs.forEachIndexed { i, t ->
                t.setTextColor(if (i == n) accent else muted)
                t.setBackgroundColor(if (i == n) active else side)
                t.setTypeface(null, if (i == n) Typeface.BOLD else Typeface.NORMAL)
            }
        }
        val bar = LinearLayout(this)
        tabs.forEachIndexed { i, t ->
            t.setOnClickListener { select(i) }
            bar.addView(t, LinearLayout.LayoutParams(0, -1, 1f))
        }
        select(tab)

        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(bg)
            addView(header, LinearLayout.LayoutParams(-1, dp(52)))
            addView(divider(), LinearLayout.LayoutParams(-1, dp(1)))
            addView(host, LinearLayout.LayoutParams(-1, 0, 1f))
            addView(divider(), LinearLayout.LayoutParams(-1, dp(1)))
            addView(bar, LinearLayout.LayoutParams(-1, dp(56)))
        })
    }

    override fun onSaveInstanceState(outState: Bundle) {
        outState.putInt("tab", tab)
        super.onSaveInstanceState(outState)
    }

    override fun onResume() {
        super.onResume()
        ui.post(poll)
    }

    override fun onPause() {
        ui.removeCallbacks(poll)
        super.onPause()
    }

    private fun running() = try { Core.nativeIsRunning() == 1 } catch (_: Throwable) { false }

    private fun refresh() {
        val run = running()
        val busy = ZedVpnService.starting
        status.text = when {
            ZedVpnService.lastError.isNotEmpty() && !run && !busy -> ZedVpnService.lastError
            run -> S.running
            busy -> S.starting
            else -> S.idle
        }
        startBtn.isEnabled = !(run || busy)
        startBtn.alpha = if (startBtn.isEnabled) 1f else 0.5f
        stopBtn.isEnabled = run || busy
        stopBtn.alpha = if (stopBtn.isEnabled) 1f else 0.5f
        sniBox.isEnabled = !(run || busy)
        sniValue.text = sniBox.text
        if (!run) since = 0L else if (since == 0L) since = SystemClock.elapsedRealtime()
        val s = if (run) (SystemClock.elapsedRealtime() - since) / 1000 else 0
        uptime.text = String.format(Locale.US, "%02d:%02d:%02d", s / 3600, s % 3600 / 60, s % 60)
        caStatus.text = if (caInstalled()) S.caInstalled else S.caMissing
        try {
            val more = Core.nativeDrainLog()
            if (more.isNotEmpty()) {
                logText.append(more).append('\n')
                if (logText.length > 20000) logText.delete(0, logText.length - 16000)
                logView.text = logText
                recentView.text = logText.trimEnd().lines().takeLast(6).joinToString("\n")
            }
        } catch (_: Throwable) {}
    }

    // ------------------------------------------------------------ start / stop

    private fun stop() {
        startService(Intent(this, ZedVpnService::class.java).setAction(ZedVpnService.ACTION_STOP))
    }

    private fun start() {
        if (running() || ZedVpnService.starting) return
        val sni = sniBox.text.toString().trim().lowercase()
        if (!Regex("^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$").matches(sni)) {
            Toast.makeText(this, S.sniBad, Toast.LENGTH_LONG).show()
            return
        }
        pendingSni = sni
        getSharedPreferences("zed", MODE_PRIVATE).edit().putString("sni", sni).apply()
        val ca = Core.nativeEnsureCa(filesDir.absolutePath)
        if (ca.startsWith("ERROR")) {
            Toast.makeText(this, ca, Toast.LENGTH_LONG).show()
            return
        }
        if (!caInstalled()) {
            AlertDialog.Builder(this)
                .setTitle(S.askCaTitle)
                .setMessage(S.askCaBody)
                .setPositiveButton(S.installNow) { _, _ -> installCa() }
                .setNegativeButton(S.continueAnyway) { _, _ -> askVpn() }
                .show()
        } else {
            askVpn()
        }
    }

    private fun askVpn() {
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2)
        }
        val i = VpnService.prepare(this)
        if (i != null) startActivityForResult(i, REQ_VPN) else launchService()
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == REQ_VPN) {
            if (resultCode == RESULT_OK) launchService() else Toast.makeText(this, S.vpnDenied, Toast.LENGTH_LONG).show()
        }
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
    }

    private fun launchService() {
        val i = Intent(this, ZedVpnService::class.java)
            .setAction(ZedVpnService.ACTION_START)
            .putExtra(ZedVpnService.EXTRA_SNI, pendingSni)
        if (Build.VERSION.SDK_INT >= 26) startForegroundService(i) else startService(i)
    }

    // ------------------------------------------------------------ certificate

    private fun caFile(): File? {
        val p = Core.nativeEnsureCa(filesDir.absolutePath)
        return if (p.startsWith("ERROR")) null else File(p)
    }

    private fun caInstalled(): Boolean {
        return try {
            val pem = caFile()?.readBytes() ?: return false
            val ours = CertificateFactory.getInstance("X.509").generateCertificate(ByteArrayInputStream(pem)) as X509Certificate
            val ks = KeyStore.getInstance("AndroidCAStore").apply { load(null) }
            ks.aliases().toList().any { a ->
                (ks.getCertificate(a) as? X509Certificate)?.encoded?.contentEquals(ours.encoded) == true
            }
        } catch (_: Throwable) {
            false
        }
    }

    private fun installCa() {
        val pem = caFile()?.readBytes()
        if (pem == null) {
            Toast.makeText(this, "CA error", Toast.LENGTH_LONG).show()
            return
        }
        if (Build.VERSION.SDK_INT < 30) {
            // Android 10 and older: the system certificate installer takes the file directly.
            try {
                startActivity(KeyChain.createInstallIntent().putExtra(KeyChain.EXTRA_CERTIFICATE, pem).putExtra(KeyChain.EXTRA_NAME, "zed"))
                return
            } catch (_: Throwable) {
            }
        }
        saveToDownloads(pem)
        AlertDialog.Builder(this)
            .setTitle(S.caDialogTitle)
            .setMessage(S.caDialogBody)
            .setPositiveButton(S.ok) { _, _ ->
                try { startActivity(Intent(Settings.ACTION_SECURITY_SETTINGS)) } catch (_: Throwable) {}
            }
            .show()
    }

    private fun saveToDownloads(pem: ByteArray) {
        if (Build.VERSION.SDK_INT < 29) return
        try {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, "zed-ca.crt")
                put(MediaStore.Downloads.MIME_TYPE, "application/x-x509-ca-cert")
                put(MediaStore.Downloads.RELATIVE_PATH, "Download")
            }
            val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return
            contentResolver.openOutputStream(uri)?.use { it.write(pem) }
        } catch (t: Throwable) {
            Toast.makeText(this, "Could not save to Downloads: ${t.message}", Toast.LENGTH_LONG).show()
        }
    }

    companion object {
        private const val REQ_VPN = 1
        private var since = 0L
    }
}
