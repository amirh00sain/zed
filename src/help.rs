// Help text. Each language is a list of sections; a line starting with "$ " is a
// command (shown monospace), a line starting with "- " is a bullet.

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Lang {
    #[default]
    En,
    Fa,
    Ru,
    Zh,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::En, Lang::Fa, Lang::Ru, Lang::Zh];

    pub fn label(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fa => "فارسی",
            Lang::Ru => "Русский",
            Lang::Zh => "中文",
        }
    }

    pub fn rtl(self) -> bool {
        matches!(self, Lang::Fa)
    }
}

pub struct Section {
    pub title: &'static str,
    pub lines: &'static [&'static str],
}

pub fn sections(lang: Lang) -> &'static [Section] {
    match lang {
        Lang::En => EN,
        Lang::Fa => FA,
        Lang::Ru => RU,
        Lang::Zh => ZH,
    }
}

const EN: &[Section] = &[
    Section {
        title: "Quick start",
        lines: &[
            "1. Open Home. Check the port (default 8080) and the IP (127.0.0.1).",
            "2. Press Connect. zed installs its certificate (only the first time), sets the system proxy and starts listening.",
            "3. Open the sites you want. The Log tab shows what zed is doing.",
            "4. Press Disconnect to stop. The system proxy is restored.",
        ],
    },
    Section {
        title: "Home tab",
        lines: &[
            "- Port: the port zed listens on. Changes are saved automatically.",
            "- IP: 127.0.0.1 accepts connections only from this computer. 0.0.0.0 accepts connections from your whole network; use it only on a network you trust.",
            "- Fallback SNI: the server name sent in the TLS handshake when the real name is blocked. Default google.com. Saved automatically.",
            "- Set system proxy: points Windows, GNOME or KDE at zed while connected.",
            "- Install CA certificate: installs zed's certificate again (see the next section).",
        ],
    },
    Section {
        title: "Installing the CA certificate",
        lines: &[
            "zed decrypts HTTPS locally, so your system and browsers must trust zed's own certificate authority (CA). zed creates it on the first run. Files: Linux ~/.config/zed/ca.crt.pem, Windows %APPDATA%\\zed\\ca.crt.pem. Never share ca.key.pem.",
            "- Windows (automatic): Connect or Install CA certificate installs it for the current user. Windows shows a security dialog: choose Yes. Chrome, Edge and Brave use this store.",
            "- Windows, Firefox: Firefox has its own store. Open about:config and set security.enterprise_roots.enabled to true.",
            "- Linux (automatic): Connect asks for your password (pkexec or sudo) and installs the certificate in the system store. Debian, Ubuntu, Mint, Fedora, RHEL, Arch and openSUSE are supported.",
            "- Linux, Chrome and Chromium: install certutil (Debian/Ubuntu: $ sudo apt install libnss3-tools; Fedora: $ sudo dnf install nss-tools). zed then adds the CA to the browser database when you connect or install again.",
            "- Linux, Firefox: when certutil is available, zed adds the CA to each Firefox profile. Otherwise import ~/.config/zed/ca.crt.pem in Settings > Privacy & Security > Certificates > View Certificates > Authorities > Import, and tick Trust this CA to identify websites.",
            "- Linux, manual (Debian/Ubuntu):",
            "$ sudo cp ~/.config/zed/ca.crt.pem /usr/local/share/ca-certificates/zed-ca.crt",
            "$ sudo update-ca-certificates",
            "- Android: press Save CA to Downloads. The file zed-ca.crt is saved in the Download folder. Open it from the Files app, or go to Settings > Security > Encryption & credentials > Install a certificate > CA certificate and choose zed-ca.crt. Android shows a warning about network monitoring; this is expected. Chrome trusts user certificates; most other apps do not.",
            "- Check: after installing, a site opened through zed shows no certificate warning. If it does, press Install CA certificate again and restart the browser.",
            "- Remove (Linux): $ zed --uninstall-ca   Remove (Windows): $ certutil -user -delstore Root 'Zed Local CA'   then delete the zed folder in %APPDATA%.",
        ],
    },
    Section {
        title: "Log tab",
        lines: &[
            "Shows every connection: CONNECT host -> IP, when the real SNI is blocked and zed retries, and errors. Copy copies all lines. Clear empties the list.",
        ],
    },
    Section {
        title: "Updates (About tab)",
        lines: &[
            "zed checks GitHub releases for a newer version when it starts. About shows the latest version and the downloads with their SHA-256 checksums.",
            "- Download saves the program to zed-update.part next to zed. Pause stops it; Resume continues from the same place, also after you restart zed.",
            "- When the file is complete, its SHA-256 checksum is compared with GitHub's. If it does not match, the update is discarded.",
            "- Install and restart replaces zed and starts the new version. Disconnect first.",
            "- Android: updates are not automatic. Install the new APK from the release page.",
        ],
    },
    Section {
        title: "Troubleshooting",
        lines: &[
            "- Port already in use: choose another port, for example 9090.",
            "- Certificate warning in the browser: the CA is not trusted yet. Install it again (see above) and restart the browser.",
            "- DoH resolution failed: no internet connection, or 1.1.1.1 is blocked on your network.",
            "- A site is still blocked: try another fallback SNI that the same servers accept, for example www.google.com.",
            "- The browser ignores the proxy: set the proxy in the browser yourself to 127.0.0.1 and the port.",
            "- Chinese or Persian text shows boxes: zed uses fonts from your system. Install a Chinese font (Linux: fonts-droid-fallback) or an Arabic font (Linux: fonts-dejavu).",
        ],
    },
    Section {
        title: "Security",
        lines: &[
            "- ca.key.pem is the private key of zed's CA. Anyone who has it can create certificates your system trusts. Keep it private (on Linux zed sets permission 600).",
            "- Do not listen on 0.0.0.0 on public networks.",
            "- Remove the CA when you stop using zed.",
        ],
    },
];

const FA: &[Section] = &[
    Section {
        title: "شروع سریع",
        lines: &[
            "۱. تب Home را باز کن. پورت (پیش‌فرض ۸۰۸۰) و IP (127.0.0.1) را بررسی کن.",
            "۲. روی Connect بزن. zed گواهی خودش را فقط بار اول نصب می‌کند، پروکسی سیستم را تنظیم می‌کند و شروع به گوش دادن می‌کند.",
            "۳. سایت‌های موردنظر را باز کن. تب Log نشان می‌دهد zed چه کاری انجام می‌دهد.",
            "۴. برای توقف روی Disconnect بزن. پروکسی سیستم به حالت قبل برمی‌گردد.",
        ],
    },
    Section {
        title: "تب Home",
        lines: &[
            "- Port: پورتی که zed روی آن گوش می‌دهد. تغییرات خودکار ذخیره می‌شوند.",
            "- IP: 127.0.0.1 فقط اتصال‌های همین کامپیوتر را می‌پذیرد. 0.0.0.0 اتصال‌های کل شبکه را می‌پذیرد؛ فقط در شبکه‌ی مطمئن استفاده کن.",
            "- Fallback SNI: نام سروری که در هنگام بلاک بودن نام اصلی در TLS فرستاده می‌شود. پیش‌فرض google.com و خودکار ذخیره می‌شود.",
            "- Set system proxy: هنگام اتصال، ویندوز، GNOME یا KDE را به zed وصل می‌کند.",
            "- Install CA certificate: گواهی zed را دوباره نصب می‌کند (بخش بعدی را ببین).",
        ],
    },
    Section {
        title: "نصب گواهی CA",
        lines: &[
            "zed مربوط به HTTPS را به‌صورت محلی باز می‌کند، پس سیستم و مرورگرها باید به مرجع گواهی (CA) خود zed اعتماد کنند. zed این گواهی را در اولین اجرا می‌سازد. مسیر فایل‌ها: لینوکس ~/.config/zed/ca.crt.pem و ویندوز %APPDATA%\\zed\\ca.crt.pem. فایل ca.key.pem را هرگز به کسی نده.",
            "- ویندوز (خودکار): Connect یا Install CA certificate گواهی را برای کاربر فعلی نصب می‌کند. ویندوز یک پنجره‌ی امنیتی نشان می‌دهد: Yes را بزن. Chrome، Edge و Brave از همین مخزن استفاده می‌کنند.",
            "- ویندوز، Firefox: فایرفاکس مخزن جداگانه دارد. در about:config مقدار security.enterprise_roots.enabled را true کن.",
            "- لینوکس (خودکار): با Connect رمز عبور (pkexec یا sudo) خواسته می‌شود و گواهی در مخزن سیستم نصب می‌شود. Debian، Ubuntu، Mint، Fedora، RHEL، Arch و openSUSE پشتیبانی می‌شوند.",
            "- لینوکس، Chrome و Chromium: certutil را نصب کن (Debian/Ubuntu: $ sudo apt install libnss3-tools ؛ Fedora: $ sudo dnf install nss-tools). بعد از آن zed هنگام اتصال یا نصب دوباره، گواهی را به پایگاه داده‌ی مرورگر هم اضافه می‌کند.",
            "- لینوکس، Firefox: اگر certutil باشد، zed گواهی را به هر پروفایل فایرفاکس اضافه می‌کند. در غیر این صورت ~/.config/zed/ca.crt.pem را از Settings > Privacy & Security > Certificates > View Certificates > Authorities > Import وارد کن و گزینه‌ی Trust this CA to identify websites را تیک بزن.",
            "- لینوکس، نصب دستی (Debian/Ubuntu):",
            "$ sudo cp ~/.config/zed/ca.crt.pem /usr/local/share/ca-certificates/zed-ca.crt",
            "$ sudo update-ca-certificates",
            "- اندروید: دکمه‌ی Save CA to Downloads را بزن. فایل zed-ca.crt در پوشه‌ی Download ذخیره می‌شود. آن را از برنامه‌ی Files باز کن، یا به Settings > Security > Encryption & credentials > Install a certificate > CA certificate برو و zed-ca.crt را انتخاب کن. اندروید هشدار نظارت روی شبکه نشان می‌دهد که طبیعی است. Chrome به گواهی کاربر اعتماد می‌کند، بیشتر برنامه‌های دیگر نه.",
            "- بررسی: بعد از نصب، سایتی که از طریق zed باز می‌شود نباید هشدار گواهی نشان دهد. اگر نشان داد، Install CA certificate را دوباره بزن و مرورگر را ببند و باز کن.",
            "- حذف (لینوکس): $ zed --uninstall-ca   حذف (ویندوز): $ certutil -user -delstore Root 'Zed Local CA'   سپس پوشه‌ی zed در %APPDATA% را پاک کن.",
        ],
    },
    Section {
        title: "تب Log",
        lines: &[
            "هر اتصال را نشان می‌دهد: CONNECT host -> IP، زمانی که SNI اصلی بلاک است و zed دوباره تلاش می‌کند، و خطاها. Copy همه‌ی خط‌ها را کپی می‌کند و Clear فهرست را خالی می‌کند.",
        ],
    },
    Section {
        title: "به‌روزرسانی (تب About)",
        lines: &[
            "zed هنگام اجرا، ریلیزهای GitHub را برای نسخه‌ی جدیدتر بررسی می‌کند. در About آخرین نسخه و فایل‌ها همراه checksum SHA-256 دیده می‌شوند.",
            "- Download فایل برنامه را در zed-update.part کنار zed ذخیره می‌کند. Pause آن را متوقف می‌کند و Resume از همان جا ادامه می‌دهد، حتی بعد از بستن و باز کردن zed.",
            "- وقتی فایل کامل شد، checksum آن با مقدار GitHub مقایسه می‌شود. اگر یکی نبود، به‌روزرسانی حذف می‌شود.",
            "- Install and restart، zed را جایگزین می‌کند و نسخه‌ی جدید را اجرا می‌کند. قبلش Disconnect کن.",
            "- اندروید: به‌روزرسانی خودکار نیست. APK جدید را از صفحه‌ی ریلیز نصب کن.",
        ],
    },
    Section {
        title: "عیب‌یابی",
        lines: &[
            "- پورت در حال استفاده است: پورت دیگری مثل ۹۰۹۰ انتخاب کن.",
            "- هشدار گواهی در مرورگر: CA هنوز مورد اعتماد نیست. دوباره نصبش کن (بالا را ببین) و مرورگر را ببند و باز کن.",
            "- DoH resolution failed: اینترنت وصل نیست یا 1.1.1.1 در شبکه‌ات بلاک است.",
            "- سایت همچنان بلاک است: یک Fallback SNI دیگر که همان سرورها قبول می‌کنند امتحان کن، مثلاً www.google.com.",
            "- مرورگر پروکسی را نمی‌گیرد: پروکسی را خودت در مرورگر روی 127.0.0.1 و پورت تنظیم کن.",
            "- متن چینی یا فارسی به‌صورت مربع نشان داده می‌شود: zed از فونت‌های سیستم استفاده می‌کند. یک فونت چینی (لینوکس: fonts-droid-fallback) یا عربی (لینوکس: fonts-dejavu) نصب کن.",
        ],
    },
    Section {
        title: "امنیت",
        lines: &[
            "- ca.key.pem کلید خصوصی CA zed است. هر کس آن را داشته باشد می‌تواند گواهی‌هایی بسازد که سیستم به آن‌ها اعتماد می‌کند. آن را خصوصی نگه دار (در لینوکس zed دسترسی 600 می‌گذارد).",
            "- روی شبکه‌های عمومی 0.0.0.0 را انتخاب نکن.",
            "- وقتی دیگر از zed استفاده نمی‌کنی، CA را حذف کن.",
        ],
    },
];

const RU: &[Section] = &[
    Section {
        title: "Быстрый старт",
        lines: &[
            "1. Откройте Home. Проверьте порт (по умолчанию 8080) и IP (127.0.0.1).",
            "2. Нажмите Connect. zed установит свой сертификат (только при первом запуске), включит системный прокси и начнёт слушать порт.",
            "3. Откройте нужные сайты. На вкладке Log видно, что делает zed.",
            "4. Для остановки нажмите Disconnect. Системный прокси будет восстановлен.",
        ],
    },
    Section {
        title: "Вкладка Home",
        lines: &[
            "- Port: порт, на котором слушает zed. Изменения сохраняются автоматически.",
            "- IP: 127.0.0.1 принимает подключения только с этого компьютера. 0.0.0.0 принимает подключения из всей сети; используйте только в доверенной сети.",
            "- Fallback SNI: имя сервера, которое отправляется в TLS, если настоящее имя заблокировано. По умолчанию google.com. Сохраняется автоматически.",
            "- Set system proxy: при подключении направляет Windows, GNOME или KDE на zed.",
            "- Install CA certificate: снова устанавливает сертификат zed (см. следующий раздел).",
        ],
    },
    Section {
        title: "Установка сертификата CA",
        lines: &[
            "zed расшифровывает HTTPS локально, поэтому система и браузеры должны доверять собственному центру сертификации zed (CA). zed создаёт его при первом запуске. Файлы: Linux ~/.config/zed/ca.crt.pem, Windows %APPDATA%\\zed\\ca.crt.pem. Никогда не передавайте ca.key.pem.",
            "- Windows (автоматически): Connect или Install CA certificate устанавливает сертификат для текущего пользователя. Windows покажет окно безопасности: выберите Да (Yes). Chrome, Edge и Brave используют это хранилище.",
            "- Windows, Firefox: у Firefox своё хранилище. В about:config установите security.enterprise_roots.enabled в true.",
            "- Linux (автоматически): при Connect запрашивается пароль (pkexec или sudo), и сертификат устанавливается в системное хранилище. Поддерживаются Debian, Ubuntu, Mint, Fedora, RHEL, Arch и openSUSE.",
            "- Linux, Chrome и Chromium: установите certutil (Debian/Ubuntu: $ sudo apt install libnss3-tools; Fedora: $ sudo dnf install nss-tools). Затем zed добавит сертификат в базу браузера при подключении или повторной установке.",
            "- Linux, Firefox: если certutil есть, zed добавит сертификат в каждый профиль Firefox. Иначе импортируйте ~/.config/zed/ca.crt.pem в Settings > Privacy & Security > Certificates > View Certificates > Authorities > Import и отметьте Trust this CA to identify websites.",
            "- Linux, вручную (Debian/Ubuntu):",
            "$ sudo cp ~/.config/zed/ca.crt.pem /usr/local/share/ca-certificates/zed-ca.crt",
            "$ sudo update-ca-certificates",
            "- Android: нажмите Save CA to Downloads. Файл zed-ca.crt сохранится в папку Download. Откройте его в приложении Files или перейдите в Settings > Security > Encryption & credentials > Install a certificate > CA certificate и выберите zed-ca.crt. Android покажет предупреждение о сетевом мониторинге — это нормально. Chrome доверяет пользовательским сертификатам, большинство других приложений — нет.",
            "- Проверка: после установки сайт, открытый через zed, не должен показывать предупреждение о сертификате. Если показывает, снова нажмите Install CA certificate и перезапустите браузер.",
            "- Удаление (Linux): $ zed --uninstall-ca   Удаление (Windows): $ certutil -user -delstore Root 'Zed Local CA'   затем удалите папку zed в %APPDATA%.",
        ],
    },
    Section {
        title: "Вкладка Log",
        lines: &[
            "Показывает каждое соединение: CONNECT host -> IP, случаи, когда настоящий SNI заблокирован и zed повторяет попытку, и ошибки. Copy копирует все строки, Clear очищает список.",
        ],
    },
    Section {
        title: "Обновления (вкладка About)",
        lines: &[
            "При запуске zed проверяет релизы на GitHub. В About показаны последняя версия и файлы с контрольными суммами SHA-256.",
            "- Download сохраняет программу в zed-update.part рядом с zed. Pause останавливает загрузку, Resume продолжает с того же места, даже после перезапуска zed.",
            "- Когда файл загружен полностью, его SHA-256 сравнивается с значением GitHub. Если не совпадает, обновление удаляется.",
            "- Install and restart заменяет zed и запускает новую версию. Сначала выполните Disconnect.",
            "- Android: обновления не автоматические. Установите новый APK со страницы релиза.",
        ],
    },
    Section {
        title: "Решение проблем",
        lines: &[
            "- Порт занят: выберите другой порт, например 9090.",
            "- Предупреждение о сертификате в браузере: CA ещё не доверен. Установите его снова (см. выше) и перезапустите браузер.",
            "- DoH resolution failed: нет интернета или 1.1.1.1 заблокирован в вашей сети.",
            "- Сайт всё ещё заблокирован: попробуйте другой Fallback SNI, который принимают те же серверы, например www.google.com.",
            "- Браузер не использует прокси: задайте прокси в браузере вручную: 127.0.0.1 и порт.",
            "- Китайский или персидский текст отображается квадратами: zed использует системные шрифты. Установите китайский шрифт (Linux: fonts-droid-fallback) или арабский (Linux: fonts-dejavu).",
        ],
    },
    Section {
        title: "Безопасность",
        lines: &[
            "- ca.key.pem — закрытый ключ CA zed. Любой, у кого он есть, может создавать сертификаты, которым доверяет система. Храните его в секрете (в Linux zed ставит права 600).",
            "- Не слушайте 0.0.0.0 в публичных сетях.",
            "- Удалите CA, когда перестанете пользоваться zed.",
        ],
    },
];

const ZH: &[Section] = &[
    Section {
        title: "快速开始",
        lines: &[
            "1. 打开 Home 页。检查端口（默认 8080）和 IP（127.0.0.1）。",
            "2. 点击 Connect。zed 会安装自己的证书（仅首次），设置系统代理并开始监听。",
            "3. 打开需要的网站。Log 页会显示 zed 的运行情况。",
            "4. 点击 Disconnect 停止。系统代理会恢复原状。",
        ],
    },
    Section {
        title: "Home 页",
        lines: &[
            "- Port：zed 监听的端口。修改后自动保存。",
            "- IP：127.0.0.1 只接受本机连接。0.0.0.0 接受整个网络的连接；只在可信网络中使用。",
            "- Fallback SNI：当真实域名被封锁时，在 TLS 握手中发送的服务器名。默认 google.com，自动保存。",
            "- Set system proxy：连接时将 Windows、GNOME 或 KDE 的代理指向 zed。",
            "- Install CA certificate：重新安装 zed 的证书（见下一节）。",
        ],
    },
    Section {
        title: "安装 CA 证书",
        lines: &[
            "zed 在本地解密 HTTPS，因此系统和浏览器必须信任 zed 自己的证书颁发机构（CA）。zed 在首次运行时创建它。文件位置：Linux ~/.config/zed/ca.crt.pem，Windows %APPDATA%\\zed\\ca.crt.pem。切勿分享 ca.key.pem。",
            "- Windows（自动）：Connect 或 Install CA certificate 会为当前用户安装证书。Windows 会弹出安全提示，选择“是”（Yes）。Chrome、Edge 和 Brave 使用这个证书库。",
            "- Windows，Firefox：Firefox 有自己的证书库。在 about:config 中将 security.enterprise_roots.enabled 设为 true。",
            "- Linux（自动）：点击 Connect 时会要求输入密码（pkexec 或 sudo），然后把证书安装到系统证书库。支持 Debian、Ubuntu、Mint、Fedora、RHEL、Arch 和 openSUSE。",
            "- Linux，Chrome 和 Chromium：安装 certutil（Debian/Ubuntu：$ sudo apt install libnss3-tools；Fedora：$ sudo dnf install nss-tools）。之后连接或重新安装时，zed 会把证书加入浏览器数据库。",
            "- Linux，Firefox：如果有 certutil，zed 会把证书加入每个 Firefox 配置文件。否则请在 Settings > Privacy & Security > Certificates > View Certificates > Authorities > Import 中导入 ~/.config/zed/ca.crt.pem，并勾选 Trust this CA to identify websites。",
            "- Linux，手动（Debian/Ubuntu）：",
            "$ sudo cp ~/.config/zed/ca.crt.pem /usr/local/share/ca-certificates/zed-ca.crt",
            "$ sudo update-ca-certificates",
            "- Android：点击 Save CA to Downloads。文件 zed-ca.crt 会保存到 Download 文件夹。用“文件”应用打开它，或进入 Settings > Security > Encryption & credentials > Install a certificate > CA certificate 并选择 zed-ca.crt。Android 会提示网络可能被监控，这是正常的。Chrome 信任用户证书，大多数其他应用不信任。",
            "- 检查：安装后，通过 zed 打开的网站不应再显示证书警告。如果仍然显示，请再次点击 Install CA certificate 并重启浏览器。",
            "- 卸载（Linux）：$ zed --uninstall-ca；卸载（Windows）：$ certutil -user -delstore Root 'Zed Local CA'，然后删除 %APPDATA% 中的 zed 文件夹。",
        ],
    },
    Section {
        title: "Log 页",
        lines: &[
            "显示每一次连接：CONNECT host -> IP、真实 SNI 被封锁并重试的情况，以及错误。Copy 复制全部内容，Clear 清空列表。",
        ],
    },
    Section {
        title: "更新（About 页）",
        lines: &[
            "zed 启动时会检查 GitHub 发布版本。About 页显示最新版本和附带 SHA-256 校验值的下载文件。",
            "- Download 会把程序保存为 zed 旁边的 zed-update.part。Pause 暂停，Resume 从同一位置继续，即使重启 zed 之后也可以。",
            "- 文件完整下载后，会与 GitHub 提供的 SHA-256 进行比对。不一致则丢弃更新。",
            "- Install and restart 会替换 zed 并启动新版本。请先 Disconnect。",
            "- Android：不会自动更新。请从发布页面安装新的 APK。",
        ],
    },
    Section {
        title: "故障排除",
        lines: &[
            "- 端口被占用：选择其他端口，例如 9090。",
            "- 浏览器显示证书警告：CA 尚未受信任。请重新安装（见上文）并重启浏览器。",
            "- DoH resolution failed：没有网络连接，或你的网络屏蔽了 1.1.1.1。",
            "- 网站仍被封锁：尝试同一服务器也接受的其他 Fallback SNI，例如 www.google.com。",
            "- 浏览器没有使用代理：请在浏览器中手动将代理设为 127.0.0.1 和端口。",
            "- 中文或波斯文显示为方块：zed 使用系统字体。请安装中文字体（Linux：fonts-droid-fallback）或阿拉伯文字体（Linux：fonts-dejavu）。",
        ],
    },
    Section {
        title: "安全",
        lines: &[
            "- ca.key.pem 是 zed CA 的私钥。任何拥有它的人都可以签发系统会信任的证书。请妥善保管（在 Linux 上 zed 会将其权限设为 600）。",
            "- 不要在公共网络上监听 0.0.0.0。",
            "- 不再使用 zed 时，请删除 CA。",
        ],
    },
];
