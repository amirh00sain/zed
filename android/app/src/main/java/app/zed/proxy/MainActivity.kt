package app.zed.proxy

import android.Manifest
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
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate

class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var status: TextView
    private lateinit var toggle: Button
    private lateinit var sniBox: EditText
    private lateinit var caStatus: TextView
    private lateinit var logView: TextView
    private val logText = StringBuilder()
    private var pendingSni = "google.com"

    private val poll = object : Runnable {
        override fun run() {
            refresh()
            ui.postDelayed(this, 700)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val d = resources.displayMetrics.density
        fun dp(v: Int) = (v * d).toInt()

        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(24), dp(20), dp(24))
        }
        col.addView(TextView(this).apply { text = "zed"; textSize = 30f; setTypeface(null, Typeface.BOLD) })
        status = TextView(this).apply { textSize = 16f; setPadding(0, dp(8), 0, dp(12)) }
        col.addView(status)
        toggle = Button(this).apply { setOnClickListener { onToggle() } }
        col.addView(toggle)

        col.addView(TextView(this).apply { text = S.sniLabel; setPadding(0, dp(20), 0, 0) })
        sniBox = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setSingleLine()
            setText(getSharedPreferences("zed", MODE_PRIVATE).getString("sni", "google.com"))
        }
        col.addView(sniBox)

        caStatus = TextView(this).apply { setPadding(0, dp(20), 0, dp(4)) }
        col.addView(caStatus)
        col.addView(Button(this).apply { text = S.installCa; setOnClickListener { installCa() } })

        col.addView(TextView(this).apply { text = S.logTitle; setPadding(0, dp(20), 0, dp(4)); setTypeface(null, Typeface.BOLD) })
        logView = TextView(this).apply {
            typeface = Typeface.MONOSPACE
            textSize = 11f
            setTextIsSelectable(true)
            gravity = Gravity.START
        }
        col.addView(logView)
        setContentView(ScrollView(this).apply { addView(col) })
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
        toggle.text = if (run || busy) S.stop else S.start
        sniBox.isEnabled = !(run || busy)
        caStatus.text = if (caInstalled()) S.caInstalled else S.caMissing
        try {
            val more = Core.nativeDrainLog()
            if (more.isNotEmpty()) {
                logText.append(more).append('\n')
                if (logText.length > 20000) logText.delete(0, logText.length - 16000)
                logView.text = logText
            }
        } catch (_: Throwable) {}
    }

    // ------------------------------------------------------------ start / stop

    private fun onToggle() {
        if (running() || ZedVpnService.starting) {
            startService(Intent(this, ZedVpnService::class.java).setAction(ZedVpnService.ACTION_STOP))
            return
        }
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
    }
}
