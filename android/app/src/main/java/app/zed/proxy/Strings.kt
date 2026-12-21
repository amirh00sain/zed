package app.zed.proxy

import java.util.Locale

/** English and Persian texts; the app follows the phone's language. */
object S {
    private val fa = Locale.getDefault().language == "fa"
    private fun t(en: String, fa: String) = if (this.fa) fa else en

    val idle get() = t("Disconnected", "قطع")
    val starting get() = t("Connecting...", "در حال اتصال...")
    val running get() = t("Connected: all apps go through zed", "متصل: همه‌ی برنامه‌ها از zed عبور می‌کنند")
    val start get() = t("Start", "شروع")
    val stop get() = t("Stop", "توقف")
    val sniLabel get() = t("Fallback SNI (used when the real site name is blocked)", "SNI جایگزین (وقتی نام اصلی سایت بلاک است)")
    val sniBad get() = t("Invalid host name", "نام میزبان نامعتبر است")
    val caInstalled get() = t("Certificate: installed", "گواهی: نصب شده")
    val caMissing get() = t("Certificate: NOT installed (HTTPS will not work in browsers)", "گواهی: نصب نشده (HTTPS در مرورگر کار نمی‌کند)")
    val installCa get() = t("Install certificate", "نصب گواهی")
    val caDialogTitle get() = t("Install the certificate", "نصب گواهی")
    val caDialogBody get() = t(
        "Android needs you to install zed's certificate yourself.\n\n" +
            "1. A file named zed-ca.crt was saved in your Downloads folder.\n" +
            "2. Settings opens next: Security > Encryption & credentials > Install a certificate > CA certificate.\n" +
            "3. Choose zed-ca.crt (confirm the warning and your screen lock).\n\n" +
            "Browsers such as Chrome trust it. Most other apps ignore user certificates; zed lets those apps connect directly.",
        "اندروید می‌خواهد خودت گواهی zed را نصب کنی.\n\n" +
            "۱. فایل zed-ca.crt در پوشه‌ی Downloads ذخیره شد.\n" +
            "۲. حالا تنظیمات باز می‌شود: Security > Encryption & credentials > Install a certificate > CA certificate.\n" +
            "۳. فایل zed-ca.crt را انتخاب کن (هشدار و قفل صفحه را تأیید کن).\n\n" +
            "مرورگرهایی مثل Chrome به آن اعتماد می‌کنند. بیشتر برنامه‌های دیگر گواهی کاربر را نادیده می‌گیرند؛ zed این برنامه‌ها را مستقیم وصل می‌کند.",
    )
    val askCaTitle get() = t("Certificate not installed", "گواهی نصب نشده")
    val askCaBody get() = t("Without it HTTPS sites will show errors in your browser. Install it first?", "بدون آن سایت‌های HTTPS در مرورگر خطا می‌دهند. اول نصبش کنیم؟")
    val installNow get() = t("Install now", "نصب کن")
    val continueAnyway get() = t("Continue anyway", "بدون نصب ادامه بده")
    val ok get() = t("OK", "باشه")
    val logTitle get() = t("Log", "لاگ")
    val notifTitle get() = t("zed VPN is on", "VPN زد روشن است")
    val notifStop get() = t("Stop", "توقف")
    val vpnDenied get() = t("VPN permission was not granted", "مجوز VPN داده نشد")
    val uptime get() = t("Uptime", "مدت اتصال")
    val activity get() = t("Activity", "فعالیت")
    val copy get() = t("Copy", "کپی")
    val clear get() = t("Clear", "پاک کردن")
    val helpBody get() = t(
        "1. Press Install certificate and follow the steps.\n2. Press Start and allow the VPN.\n3. To change the SNI, stop first, then edit it in the Connection tab.",
        "۱. «نصب گواهی» را بزن و مراحل را انجام بده.\n۲. «شروع» را بزن و مجوز VPN را بده.\n۳. برای تغییر SNI اول «توقف» را بزن و بعد در تب Connection ویرایشش کن.",
    )
}
