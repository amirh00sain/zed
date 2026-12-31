package app.zed.proxy;

/**
 * JNI surface of the upstream Rust core (android/rust -> libzed_android.so).
 * Class name/package must stay exactly this: the Rust exports are
 * Java_app_zed_proxy_Core_*. This file is part of the minimal Java shim;
 * everything else in the app is Rust (see HANDOVER.md).
 */
public final class Core {
    static {
        System.loadLibrary("zed_android");
    }

    private Core() {
    }

    /** Creates or loads the CA in dir. Returns the path of ca.crt.pem, or "ERROR: ...". */
    public static native String nativeEnsureCa(String dir);

    /** Starts the tunnel on a duplicate of tunFd. Returns "" or an error text. */
    public static native String nativeStart(int tunFd, int mtu, String sni, String dir);

    /** Stops the tunnel and waits for it. Do not call on the main thread. */
    public static native void nativeStop();

    public static native int nativeIsRunning();

    /** Log lines since the last call, separated by newlines. */
    public static native String nativeDrainLog();
}
