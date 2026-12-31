package app.zed.proxy.rust;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.VpnService;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;

/**
 * Minimal Java shim: transparent activity that only collects the VPN
 * permission (and notification permission) result, then starts
 * ZedVpnService and finishes. NativeActivity cannot receive
 * onActivityResult in Rust, hence this ~40-line helper.
 */
public class PermActivity extends Activity {
    private static final int REQ_VPN = 1;
    private static final int REQ_NOTIF = 2;
    // Recreation (rotation/process) must not launch a second consent
    // flow or a second service start.
    private static boolean inFlight = false;
    private String sni = "google.com";

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        String extra = getIntent() != null ? getIntent().getStringExtra(ZedVpnService.EXTRA_SNI) : null;
        if (extra != null) sni = extra;
        if (savedInstanceState != null || inFlight) {
            // A consent flow is already running (or this is a
            // recreation of one); do not stack another.
            if (savedInstanceState == null) finish();
            return;
        }
        inFlight = true;
        // Sequence the dialogs: notification permission first, then
        // VPN consent. Firing both at once (v6) let one cancel the
        // other.
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                        != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, REQ_NOTIF);
        } else {
            askVpnConsent();
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_NOTIF) {
            boolean granted = grantResults.length > 0
                    && grantResults[0] == PackageManager.PERMISSION_GRANTED;
            // Denied notification permission is not a dead end: the
            // VPN still runs, only the ongoing notification (and
            // its Stop action) is hidden; Stop in the app works.
            Log.i("zed", "notification permission granted=" + granted);
            askVpnConsent();
        }
    }

    private void askVpnConsent() {
        try {
            Intent prepare = VpnService.prepare(this);
            if (prepare != null) {
                Log.i("zed", "asking VPN consent");
                startActivityForResult(prepare, REQ_VPN);
            } else {
                Log.i("zed", "VPN consent already granted");
                launch();
            }
        } catch (Throwable t) {
            Log.e("zed", "VPN consent failed to open", t);
            ZedVpnService.lastError = "Could not open VPN permission: " + t.getMessage();
            finish();
        }
    }

    @Override
    protected void onDestroy() {
        if (isFinishing()) inFlight = false;
        super.onDestroy();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_VPN) {
            if (resultCode == RESULT_OK) {
                Log.i("zed", "VPN consent granted");
                launch();
            } else {
                Log.i("zed", "VPN consent denied/cancelled, result=" + resultCode);
                ZedVpnService.lastError = "VPN permission was not granted";
                finish();
            }
        }
    }

    private void launch() {
        try {
            Intent i = new Intent(this, ZedVpnService.class)
                    .setAction(ZedVpnService.ACTION_START)
                    .putExtra(ZedVpnService.EXTRA_SNI, sni);
            if (Build.VERSION.SDK_INT >= 26) {
                startForegroundService(i);
            } else {
                startService(i);
            }
            Log.i("zed", "ZedVpnService START sent, sni=" + sni);
        } catch (Throwable t) {
            Log.e("zed", "could not start ZedVpnService", t);
            ZedVpnService.lastError = "Could not start VPN service: " + t.getMessage();
        }
        finish();
    }
}
