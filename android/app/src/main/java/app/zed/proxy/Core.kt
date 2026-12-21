package app.zed.proxy

/** The Rust library (android/rust). Function names must match the JNI exports in lib.rs. */
object Core {
    init {
        System.loadLibrary("zed_android")
    }

    /** Creates or loads the CA in [dir]. Returns the path of ca.crt.pem, or "ERROR: ...". */
    @JvmStatic external fun nativeEnsureCa(dir: String): String

    /** Starts the tunnel on a duplicate of [tunFd]. Returns "" on success, otherwise an error text. Blocks briefly. */
    @JvmStatic external fun nativeStart(tunFd: Int, mtu: Int, sni: String, dir: String): String

    /** Stops the tunnel and waits for it. Do not call on the main thread. */
    @JvmStatic external fun nativeStop()

    @JvmStatic external fun nativeIsRunning(): Int

    /** Log lines since the last call, separated by newlines. */
    @JvmStatic external fun nativeDrainLog(): String
}
