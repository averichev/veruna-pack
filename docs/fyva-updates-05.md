# Фыва 0.2.0 → 0.2.1 на изолированном Releases

**Этап 5 закрыт частично.** Передача двух полных выпусков и проверка скачанных файлов воспроизведены. На Mac отдельно проверена замена файлов настоящим UpdateMac. Для приёмки нужны установка с сайта на двух чистых системах, запуск B из установленного приложения после штатного выхода A и проверка сохранённых настроек. Успешные `download`, `request_apply` и `ExitRequired` сами по себе не подтверждают запуск B.

## Что проверено 23 декабря 2026 года

| Проверка | macOS | Windows |
| --- | --- | --- |
| Сборка A и B | Universal, arm64 и x86_64 | x64 MSVC target через cargo-xwin на Mac. Нативный MSVC не запускался |
| Версия и запуск | Ресурсы, `--version` и четыре служебных события на обоих срезах, 20 быстрых запусков на версию | PE x64 GUI, VERSIONINFO обеих версий и импорты без динамического CRT. Запуск EXE не проверен |
| Упаковка и чтение | Реальные pkg и полный nupkg, установщик и архивы A/B скачаны, JWS проверен | Реальные Setup и полный nupkg, установщик и архивы A/B скачаны, JWS проверен на Mac |
| Сайт | Chromium на Mac, обе версии, размер PKG и ссылка macOS | Тот же браузер, обе версии, размер EXE и ссылка Windows. В Windows не проверено |
| Штатный TLS SDK | Клиент отверг временный корень с `UnknownIssuer` | Не запускался. Нужны Windows и доверенный HTTPS |
| Обычный выход с готовым пакетом | Изолированный повторный запуск с кэшем B оставил A. Основной процесс имитировался блокировкой | Только тесты логики SDK |
| Отказ после выхода, повтор | UpdateMac дождался вспомогательного PID. При запрете записи A осталась целой. После снятия тестового ограничения UpdateMac заменил её на B | Не проверено, нужна VM со снимком |
| Запуск B из установки | Во временной `Fyva.app` совпали `--version`, хеш и подпись. Использован `--norestart`. Установка в `/Applications`, GUI, PID и разрешения не проверены | Не проверены установка, замена, автоматический запуск и PID |
| Меню, запросы приложения, одна кошка, настройки, словарь, повторная проверка, ввод и отмена | Нет чистой тестовой сессии с разрешениями и доверенным стендом | Нет тестового хоста Windows x64 и доверенного стенда |

Рабочая Фыва, сайт, DNS и публичный Releases не изменялись. Чистых гостевых ОС в этой сессии нет. Нельзя считать хост сборки чистой установкой. Пропущенные проверки выполняются по разделам ниже. Сбой замены в тесте возник до удаления A. Автоматический откат при частично заменённых файлах и ручной ремонт с сохранением данных не доказаны.

### Исходники и инструменты

| Компонент | Использованная ревизия |
| --- | --- |
| VerunaPack 0.8.0 | [c1d6a11](https://github.com/averichev/veruna-pack/tree/c1d6a11176bc23047abbf913c78eb7e0446a46ed) и изменения этого этапа в `main` |
| Фыва | [53770b6](https://github.com/averichev/fyva/tree/53770b6c21021429b266a3de8efcd076bafe4862), дерево `151336dfd8c32ce50a2b111c8fd30ed92ecbb549`. Взято из Git, без более поздних правок соседней копии |
| Библиотека обновлений 0.1.0 | [e436474](https://github.com/averichev/veruna-desktop-updates/tree/e436474065267cfb9233f72d52162bc6ee504eb3), совпадает с `desktop/runtime/Cargo.toml` |
| Releases | [c2928c2](https://github.com/averichev/releases/blob/c2928c21b0b09547a5c19579a378cb6af49903b7/docs/cli-publication.md), штатный бинарник, чистые SQLite и файловое хранилище для каждого запуска |

На момент сверки HEAD соседней Фывы перешёл на `b5d79d7854d8d47b0395a2e99a2864c807218878`. В диапазоне от `53770b6` изменились документация, сборка сайта, шрифты и доступность ссылки на секцию загрузок. Контракты `desktop/runtime`, обе ссылки установщиков и `downloads.js` не менялись.

Mac arm64 26.6.2, Xcode 27.3, Git 2.54.0, rustc и Cargo 1.93.0, .NET SDK 10.0.105, vpk и Velopack 1.2.161, ureq 3.6.0, Python 3.14.2, OpenSSL 3.6.5, Chrome for Testing 159.0.8154.6. Для отдельной кросс-сборки использованы cargo-xwin 0.21.4, SDK 10.0.26100, clang-cl 21.1.7 и LLD 20.1.8.

В одноразовой копии `slug=fyva`, `pack_id=Fyva`, `local.fyva.Fyva`, каналы `osx-universal` и `win-x64`, UUID `43702798-2df5-4531-a733-ae67a94947bc`, один тестовый Ed25519 и `https://127.0.0.1:38443`. Для A и B `test_only=true`, `delivery=staging`, `config_sha256=43457487849c2148a4b212229191a816aee0ea209122dab06899baa318e6e11f`. Каждый новый опыт получает собственные UUID, ключ и коммиты.

| Версия | Коммит одноразовой копии | SHA-256 основного бинарника в пакете |
| --- | --- | --- |
| A · 0.2.0 | `8c253a33ed7582d2a20e5e7985ff2a094b3a9e74` | Mac `75803e9bfbeee6b0b0745cd756e89b282fcf42b2a437a8222a38581072189bad` · Windows `08968adfd73c014a8a28b64865e90ec1041dceb5fcf3571bf64886c45dd1f03d` |
| B · 0.2.1 | `8aa9f574290a2813b67ec658f18f69ffa7c6f467` | Mac `9ef34453ad8684edbb9092af4c1174dfe641ac59e8ba330f983f48de15b8d1be` · Windows `9c4c3d74561fef13095b23f2ee7ec965d11eb8399148bea59e763b9b554e816c` |

Пара для этого прогона была начата через `prepare-fyva-test.sh` до правки двух комментариев в примере профиля. Оба выпуска используют одну и ту же зафиксированную копию. Подготовка с обновлённым примером дополнительно проверена в чистом каталоге. Временный закрытый ключ не требуется ни для повторной отправки этих байтов, ни для проверки.

### Квитанции и границы проверки

| Версия | HTTP | status | release_id | published_at (Unix UTC) |
| --- | --- | --- | --- | --- |
| 0.2.0 | 201, повтор 200 | published | `25010c5c-b124-4256-bbe8-030e9087e440` | `1797979606` |
| 0.2.1 | 201, повтор 200 | published | `6fa59ca4-5596-451c-bf63-ca18f058c109` | `1797979688` |

На сервере были только два события публикации. После имитации потери ответа B квитанцию первого запроса видел только тестовый прокси. Повтор дал те же `release_id` и `published_at`. Для сайта и независимой проверки использован GET без токена. В обоих манифестах `schema_version=2` и `app=fyva`. На каждую цель приходится один installer и два archive. Все шесть файлов каждой версии совпали по размеру, SHA-256 и байтам. Оба `/latest` вернули 307 на соответствующий файл, прямые ссылки ответили 200 без перенаправления.

В этом опыте TLS проверялся раздельно. Тестовый исполняемый файл Rust доверяет одноразовому CA только внутри теста `publish::tests::loopback` и только для `127.0.0.1`. Вызываются те же проверка комплекта, multipart, POST и публичные GET, что и у CLI. Штатные CLI и [транспорт клиента](https://github.com/averichev/veruna-desktop-updates/blob/e436474065267cfb9233f72d52162bc6ee504eb3/src/transport.rs) отвергли этот CA. В системе корни не менялись. В Chromium проверена дополнительная HTTP-копия на loopback для теста API. Внешний HTTPS, скачивание через GUI на обеих системах и штатный `publish --staging` с доверенной цепочкой остаются отдельным прогоном.

### Готовность подписей к распространению

**Оба комплекта пригодны только для лабораторных проверок.** Ed25519 удостоверяет метаданные обоих пакетов и установщиков. Он не даёт доверия ОС к исполняемому файлу.

* **Mac.** `codesign --verify --strict --all-architectures` прошёл для A, B и временной замены. В обоих контейнерах каждой версии байты Fyva совпали. Сертификат arm64 и x86_64 один, SHA-256 `1f739d21294dd1595f23e0d5ba22c453104b209e0ba40dcbe21707b24e4f4dfc`. На обоих выпусках `pkgutil --check-signature` вернул `no signature` (1), `spctl --assess` для install и execute вернул `rejected` (3). Разрешённого Developer ID Installer и профиля нотариализации нет. Отправки в Apple и проверки билета не было. Перенос «Универсального доступа» остаётся открытым.
* **Windows.** В обоих выпусках у fyva.exe, Squirrel.exe и Setup таблица сертификатов отсутствует. SignTool и сертификат не предоставлены. Проверено, что vpk вызывает шаблон подписи для Squirrel.exe, Fyva_ExecutionStub.exe и Setup, пропуская готовый fyva.exe. В этом тесте путь фиксировал регистратор. Тесты [таблицы сертификатов PE](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#the-attribute-certificate-table-image-only) проверяют точный диапазон nupkg, выравнивание на 8 байт, нули, границы и структуру WIN_CERTIFICATE. Положительный образец синтетический. Доверие к подписи устанавливается отдельно через [SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/using-signtool-to-verify-a-file-signature).

## Сборка из одного снимка

Нужны Git, Python 3.11+, Rust с двумя целями Mac, Xcode, OpenSSL с Ed25519, .NET и [vpk 1.2.161](https://www.nuget.org/packages/vpk/1.2.161). При первом заполнении кэша Cargo на обоих хостах нужен SSH-доступ к `git@github.com:averichev/veruna-desktop-updates.git`. Для чистого исходного дерева Releases без `frontend/dist` сначала выполните в отдельной копии `npm --prefix frontend ci` и `npm --prefix frontend run build`. Сценарий не запускает рабочий экземпляр сервера.

### 1. Подготовить A на Mac

Начните в VerunaPack. Пути разрешено заменить. Для воспроизведения только серверного теста используйте обе строки с loopback ниже. Для работы клиентов до `prepare` задайте в `build_origin` согласованный HTTPS origin в закрытой сети. Отдельно в доверенной сессии оператора задайте `VERUNA_STAGING_ORIGIN` по конфигурации стенда. Не получайте его из скачанного выпуска. Используйте каноническое имя, без конечного слеша или явного порта по умолчанию.

```bash
set -euo pipefail
umask 077
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
pack=$PWD
fyva=$(cd ../Фыва && pwd -P)
server=$(cd ../Релизы && pwd -P)
sdk=$(cd ../veruna-desktop-updates && pwd -P)
rev=53770b6c21021429b266a3de8efcd076bafe4862
work="$(mktemp -d)/exchange"
cargo build --locked
bin=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"]+"/debug")')
export PATH="$bin:$HOME/.local/bin:$PATH"
vpk --help --skip-updates
build_origin=https://127.0.0.1:38443
export VERUNA_STAGING_ORIGIN=https://127.0.0.1:38443
scripts/fyva-staging.sh prepare "$work" "$fyva" "$build_origin" "$rev"
printf '%s\n' "$work"
```

[Подготовка](../scripts/fyva-staging.sh) один раз вызывает [prepare-fyva-test.sh](../examples/prepare-fyva-test.sh), создаёт `$work/Fyva test` без remote, отдельный `$work/test.pem`, коммит с профилем и адресом, тег `v0.2.0`, план и bundle с SHA. Профиль, его `signing.identity` и `release/updates.toml` должны совпадать с blob на этом коммите. В `$work/website/index.html` меняются ровно две ссылки. `downloads.js` остаётся исходным. Нельзя раздавать весь каталог обмена. При смене origin создайте **новую пару A/B**.

Для обеих версий нужна одна постоянная подпись Mac. Скрипт читает SHA-1 из `FYVA_SIGN_IDENTITY` или `~/.config/fyva/codesign.sha1` и отклоняет `-`. Для доверенного распространения используйте Developer ID Application. Только при наличии разрешённой инфраструктуры до обеих сборок задайте `VERUNA_MACOS_INSTALLER_IDENTITY` для Developer ID Installer и `VERUNA_MACOS_NOTARY_PROFILE` с названием профиля Keychain. [Параметры vpk](https://docs.velopack.io/reference/cli/content/vpk-osx) передаются как `--signAppIdentity`, `--signInstallIdentity` и `--notaryProfile`. Последний разрешает [отправку на нотариализацию Apple](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution). Без такого разрешения оставьте профиль незаданным.

### 2. Подготовить Windows-вход для каждой версии

Перенесите в чистый каталог `C:\Fyva-test` только `$work/fyva-windows-stage.ps1`, `$work/0.2.0.json` и `$work/0.2.0.bundle`. Для B отдельно передайте новые `0.2.1.json` и `0.2.1.bundle` после `next`. Первичный `fyva.bundle` создан до фиксации адреса и не используется. Повторите команды в **x64 Developer PowerShell** с MSVC, Windows SDK, Rust MSVC и Python, изменив `$v` на `0.2.1` для второго прохода.

```powershell
$ErrorActionPreference = 'Stop'
$root = 'C:\Fyva-test'
$v = '0.2.0'
$env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'
git clone --branch main "$root\$v.bundle" "$root\src-$v"
if ($LASTEXITCODE) { throw 'clone' }
Set-Location -LiteralPath "$root\src-$v"
git remote remove origin
if ($LASTEXITCODE) { throw 'remote' }
cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
if ($LASTEXITCODE) { throw 'runtime fetch' }
cargo fetch --locked
if ($LASTEXITCODE) { throw 'metadata fetch' }
$sign = @{}
if ($env:FYVA_AUTHENTICODE_SHA1) { $sign.SignThumbprint = $env:FYVA_AUTHENTICODE_SHA1 }
& "$root\fyva-windows-stage.ps1" -Plan "$root\$v.json" -Output "$root\Windows $v" @sign
```

[Сборщик](../examples/fyva-windows-stage.ps1) сверяет HEAD с планом и вызывает `start-windows.cmd --stage`. Штатный Build.ps1 проверяет версии, /MT и импорты через dumpbin. При настроенном отпечатке SignTool подписывает приложение и проверяет результат **до** вычисления хеша `stage.json`. Затем выполняется `tests/updates/native_startup.py`. Возвращайте на Mac только `Windows $v/stage.json` и `Windows $v/payload/fyva.exe` в каталог `$work`. Не копируйте приватный ключ или токен между хостами.

Если запрошена подпись Windows-комплекта, задайте на Mac `VERUNA_WINDOWS_SIGNER`, абсолютный путь без пробелов к разрешённому локальному исполнителю подписи. Он принимает один путь к файлу, подписывает и проверяет его на месте, возвращает ненулевой код при сбое. vpk вызывает `--signTemplate` для остальных EXE. Смена байтов основного приложения, отсутствие таблицы сертификатов у приложения, обновлятора или Setup при запросе подписи останавливают сборку. Не передавайте пароли в шаблоне. Все изменяющие байты операции завершаются до формирования JWS, `release.json` и `SHA256SUMS`.

### 3. Упаковать на Mac и перейти к B

```bash
scripts/fyva-staging.sh build "$work" 0.2.0
scripts/fyva-staging.sh next "$work"
# Повторите шаг 2 с новыми планом и bundle для 0.2.1
scripts/fyva-staging.sh build "$work" 0.2.1
```

`next` проверяет A и создаёт следующий `fix` в той же копии. Для каждой версии выполняется `cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml`. Сборка вызывает `veruna-pack build --platform all --windows-stage "$windows_stage"` с ключом только у сборщика. Затем без ключа выполняются `verify --platform all`, `publish --dry-run --json` и [проверка подписей Mac](../scripts/fyva-mac-signatures.sh). Предпросмотр `$work/$v.preview.json` и протокол `$work/check-$v.*/trust.txt` находятся вне выпуска. В `releases/$v` должно остаться девять файлов. Сохраняйте план, Git-копию с тегами и уже проверенные байты для повтора. После обеих сборок закройте доступ к временному ключу и удалите его, когда он больше не нужен.

Перед установкой на Windows передайте копии проверенных каталогов выпусков в `C:\Fyva-test\releases` и [fyva-authenticode.ps1](../scripts/fyva-authenticode.ps1) в `C:\Fyva-test`. Для обеих версий выполните в Developer PowerShell следующий цикл.

```powershell
foreach ($v in '0.2.0','0.2.1') {
    & "$root\fyva-authenticode.ps1" -Directory "$root\releases\$v" -Version $v -Stage "$root\Windows $v"
}
```

При неудаче `signtool verify /pa /all /v` зафиксируйте файл и ошибку. Не отключайте защиты ОС. Для Windows-подписи этап заканчивается только после этой проверки и повторной проверки установленного бинарника.

### Дополнительный опыт без Windows

Для повторения именно проведённого опыта замените шаги 2 и 3 следующими командами **сразу после prepare**. Нужен уже заполненный кэш cargo-xwin с принятыми условиями SDK, Rust target `x86_64-pc-windows-msvc`, LLVM и lld. [Скрипт](../scripts/fyva-cross-check.sh) собирает реальный EXE, отдельно проверяет импорты и помечает вход каталогом Cross. Не засчитывайте этот результат как нативную сборку или запуск.

```bash
export PATH="/opt/homebrew/opt/llvm/bin:/opt/homebrew/opt/lld@20/bin:$PATH"
for v in 0.2.0 0.2.1; do
    if [ "$v" = 0.2.1 ]; then scripts/fyva-staging.sh next "$work"; fi
    scripts/fyva-cross-check.sh "$work" "$v"
    scripts/fyva-staging.sh build "$work" "$v" "$work/Cross $v"
done
```

## Два режима стенда

### Автоматический опыт на loopback

В каталоге VerunaPack с собранными A и B для `https://127.0.0.1:38443` выполните следующую команду. Укажите установленный Chromium или Chrome Headless Shell в `chrome`. Без `--chrome` пропускается только проверка DOM. Требуются свободный порт и `sandbox-exec` на Mac.

```bash
chrome="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
python3 -Bu scripts/fyva-releases.py smoke "$work" --releases "$server" --sdk "$sdk" --chrome "$chrome"
```

[Сценарий](../scripts/fyva-releases.py) запускает настоящий Releases на отдельном loopback-порту. Создаёт временного администратора через stdin, приложение `fyva` в состоянии `active/public` и один токен этого приложения. При завершении отзывает токен, останавливает процесс, удаляет БД, файлы и ключи TLS. [Тестовый прокси](../scripts/fyva_smoke.py) проверяет Authorization, порядок, JSON и шесть файлов прямо в multipart. Инъекции сбоев меняют только трафик этого опыта. Хранилище сервера не редактируется.

[Проверка UpdateMac](../scripts/fyva_mac_apply.py) использует скачанные pkg A и nupkg B. Для отдельной временной .app запрещены сеть и запись за пределами каталога теста. Первый проход намеренно запрещает замену приложения после выхода PID. Сообщение `Operation not permitted` ожидаемо только в этом проходе. Второй применяет тот же пакет. Ни `sleep` вместо PID Фывы, ни запуск бинарника с `--version` не подтверждают автоматический перезапуск GUI.

### Настоящий HTTPS и две чистые машины

Этот опыт требует заново собранных для выделенного имени A и B. Используйте уже разрешённый тестовый поддомен с доверенной цепочкой, ограничьте вход тестовой сетью и оператором. У [ureq с rustls](https://docs.rs/ureq/3.6.0/ureq/#root-certificates) по умолчанию корни WebPKI. Одного импорта частного CA в системную связку недостаточно. Проверка TLS не отключается.

Запустите сервер на хосте доверенного обратного прокси. Здесь и далее `$work` относится к паре для этого HTTPS-адреса.

```bash
python3 -Bu scripts/fyva-releases.py serve "$work" --releases "$server" --sdk "$sdk" --port 18080
```

Сценарий задаёт `download.public_base_url` из `VERUNA_STAGING_ORIGIN`, сравнивает его с обеими сборками **до запуска сервера**, держит администрирование на `127.0.0.1` и использует обычный CLI. Корень сайта раздавайте отдельно, только из `$work/website`. Например, на том же хосте во втором терминале можно запустить `python3 -m http.server 18081 --bind 127.0.0.1 --directory "$work/website"`.

Пример директив для **отдельной** конфигурации Nginx в закрытой сети. `log_format` относится к контексту `http`, остальное к выделенному HTTPS server с настроенным сертификатом. Отключите кэширование этих маршрутов. Не публикуйте административные маршруты. В журнале достаточно времени, пути, статуса, кода клиента и объёма. Не пишите заголовки авторизации, тела запросов и параметры.

```nginx
log_format fyva_stage '$time_iso8601 $request_method $uri $status $body_bytes_sent $http_user_agent';

# Внутри server для тестового имени
access_log /path/to/private/fyva-stage.log fyva_stage;
proxy_set_header Host $http_host;
proxy_set_header X-Forwarded-Proto https;
proxy_http_version 1.1;
proxy_cache off;
proxy_redirect off;
location = /api/v1/publish/fyva {
    client_max_body_size 2049m;
    client_body_timeout 120s;
    proxy_request_buffering off;
    proxy_read_timeout 300s;
    proxy_next_upstream off;
    proxy_pass http://127.0.0.1:18080;
}
location ^~ /fyva/ { proxy_pass http://127.0.0.1:18080; }
location / { proxy_pass http://127.0.0.1:18081; }
```

Убедитесь, что путь `/fyva/latest/…` возвращает 307 с относительным `Location` на файл того же origin. Все `download_url` должны иметь точный HTTPS origin обеих сборок. При использовании Nginx сохраните относительные ссылки сервера директивой `proxy_redirect off`. Нельзя автоматически повторять POST или перехватывать 409. Проводите клиентские сессии по очереди либо разделите журналы по хостам, без записи ввода. Проверки CLI имеют User-Agent `veruna-pack`, независимые GET — `fyva-audit`, клиент и разовая проба TLS — `veruna-desktop-updates`. Проведите пробу до начала измерения клиентского трафика.

В консоли `fyva>` выполните `publish 0.2.0`. Дождитесь сообщения о проверке обеих подписей. Сценарий создаёт отдельные чистые копии на тегах A и B, сверяет SHA планов, запускает `veruna-pack publish <каталог> --staging` с токеном только у этого процесса. Для каждой цели складывает скачанные файлы рядом под именами из плана, выполняет `verify_fixture macos <identity-A> <update.json>` и `verify_fixture windows <identity-A> <update.json>` из закреплённого SDK. `check 0.2.0` повторяет только чтение. Оставьте сервер работающим до конца проверки B.

На **каждой ОС** проверьте HTTPS транспортом SDK. В Bash на Mac укажите уже заданные пути к SDK и VerunaPack. На Windows используйте соответствующие локальные копии и заранее укажите `$env:VERUNA_STAGING_ORIGIN` того же стенда. Не изменяйте рабочую копию SDK.

```bash
probe="$(mktemp -d)/sdk"
git clone --no-hardlinks --no-checkout "$sdk" "$probe"
git -C "$probe" checkout --detach e436474065267cfb9233f72d52162bc6ee504eb3
cp "$pack/scripts/fyva-tls.rs" "$probe/examples/"
cargo run --locked --manifest-path "$probe/Cargo.toml" --example fyva-tls
```

```powershell
$probe = Join-Path $env:TEMP ("fyva-tls-" + [guid]::NewGuid())
git clone --no-hardlinks --no-checkout $sdk $probe
git -C $probe checkout --detach e436474065267cfb9233f72d52162bc6ee504eb3
Copy-Item "$pack\scripts\fyva-tls.rs" "$probe\examples\"
cargo run --locked --manifest-path "$probe\Cargo.toml" --example fyva-tls
if ($LASTEXITCODE) { throw 'SDK TLS or manifest failed' }
```

Ожидается `SDK TLS and manifest v2 OK`. Если цепочка не проходит, исправьте сертификат или адрес стенда. Не используйте `-k`, подмену корней SDK или отключение Gatekeeper и SmartScreen.

## Приёмка в чистых системах

1. Сделайте снимки чистых VM. На обеих машинах откройте тестовую копию сайта, проверьте «v0.2.0», размер и доступность обеих кнопок. Для каждого target сверьте `/fyva/latest/darwin-universal?type=installer&format=pkg` или `/fyva/latest/windows-x86_64?type=installer&format=exe` с конкретным installer в манифесте. Скачайте именно с сайта. До запуска сравните размер и SHA-256 с доверенным планом и проверенной копией выпуска через `shasum -a 256` или `Get-FileHash -Algorithm SHA256`. Установите A штатным Installer и Setup. При блокировке ОС зафиксируйте отказ и вернитесь к подписанным сборкам.
2. Запустите Фыву из места установки. Сверьте номер меню и PID командами ниже. На Mac отдельно зафиксируйте «Универсальный доступ». При выключенной автоматике откройте и закройте меню несколько раз. Запросов клиента быть не должно. Включите исправление опечаток, добавьте тестовое исключение для другого приложения. Проверьте настройку автоматики и оставьте выбранное значение для сравнения после обновления. Если она включена, первая фоновая попытка при отсутствии истории ожидается через минуту, далее раз в 24 часа. Разделяйте её и ручную проверку.
3. Проверьте счётчик личного словаря. В новом пустом документе TextEdit или Блокнота наберите в EN `rjcvjrjn`, дважды нажмите левый Shift в пределах 350 мс. Получится «космокот». Завершите слово пробелом, не отменяйте это добавление. Подтвердите увеличение счётчика на один. Записывайте только число и исход проверки. Не читайте и не пересылайте `words.dat`, не ведите запись ввода.
4. Оставив A работающей на обеих системах, выполните `publish 0.2.1`. Для отдельного чтения служит `check 0.2.1`. Откройте сайт заново в чистом профиле, проверьте оба размера, версию B, обе загрузки и хеши. Не запускайте установщик B на машине обновления.
5. В меню A выберите «Проверить обновления». Сопоставьте UUID артефактов из `GET /fyva/manifest.json?limit=1` с журналом прокси. До команды «Скачать» допустимы только манифест и JSON своей платформы. После неё на пустом кэше ожидается один полный nupkg. Установщика, чужой платформы, дельт и повторной загрузки быть не должно. Закройте меню, выйдите обычной командой и снова запустите приложение. Должна остаться A с новым PID.
6. Повторите проверку, при необходимости выберите загрузку уже проверенного кэшированного пакета. Сохраните PID этого экземпляра A. Выберите «Установить 0.2.1 и перезапустить». Дождитесь выхода старого процесса и запуска B без ручного запуска. Проверьте одну кошку, номер в меню, прежний путь, другой PID, `--version`, хеш и подписи. Повторное открытие и проверка должны показать актуальную версию без загрузки пакета.
7. Сверьте опечатки, исключение, расписание, счётчик и поведение вымышленного слова после пробела. В TextEdit и Блокноте проверьте `ghbdtn` с пробелом → «привет » и RU, отмену через ⌃⌥Z или Ctrl+Alt+Z, `руддщ` с пробелом → `hello ` и EN, двойной левый Shift, отсутствие исправления на паузе и в исключении, подмигивание только после успешной правки. На Mac повторный запрос «Универсального доступа» запишите отдельно. По окончании выполните `exit` на сервере и остановите раздачу сайта.

### Подтверждение реального процесса

Поместите [fyva-installed.py](../scripts/fyva-installed.py) и отдельно проверенные копии полных nupkg на тестовые системы. Укажите в `trusted` каталог с подкаталогами `0.2.0` и `0.2.1`. Проверка в течение 120 секунд ждёт один новый PID по точному пути, затем сверяет байты из пакета, `--version` и повторно число процессов через две секунды. Не запускает GUI. Первый вызов повторите после отложенной установки, для второго используйте последний PID A. Если PID или путь отличаются от наблюдаемых в ОС, приёмка не пройдена.

```bash
python3 fyva-installed.py 0.2.0 "$trusted/0.2.0/Fyva-0.2.0-osx-universal-full.nupkg"
# После выбора установки, old_pid взят из последней квитанции A
python3 fyva-installed.py 0.2.1 "$trusted/0.2.1/Fyva-0.2.1-osx-universal-full.nupkg" --after "$old_pid"
codesign --verify --strict --all-architectures /Applications/Fyva.app
```

```powershell
python fyva-installed.py 0.2.0 "$trusted\0.2.0\Fyva-0.2.0-win-x64-full.nupkg"
# $oldPid взят из последней квитанции A
python fyva-installed.py 0.2.1 "$trusted\0.2.1\Fyva-0.2.1-win-x64-full.nupkg" --after $oldPid
signtool.exe verify /pa /all /v "$env:LOCALAPPDATA\Fyva\current\fyva.exe"
signtool.exe verify /pa /all /v "$env:LOCALAPPDATA\Fyva\Update.exe"
```

## Отказы и повторение

| Опыт | Фактический результат и повтор |
| --- | --- |
| Не та платформа, лишний файл, коммит, адрес, изменённый пакет, JWS или попытка поменять локальный режим в JSON | Отказ до сети. В `cargo test --locked` тест CLI использует слушающий сокет, пересчитывает неподписанные хеши повреждённых копий, проверяет отсутствие токена в дочерних инструментах, выводе и файлах |
| Ошибка авторизации и редирект POST | В `smoke` получены 401 и отказ на 307 без второго запроса. Для 403, 408, 413, 422, 503 и 507 отдельно проверены сообщения. 422 у Releases объединяет ошибки состава, размера и SHA-256 |
| POST принят, чтение не прошло | Для A ответ 201, затем подставлен 307 при GET. Отдельная проверка чтения прошла без POST. Повторить `veruna-pack publish "$dir" --check-only` |
| Обрыв B до фиксации, неверный SHA-256 | В `smoke` соединение оборвано после половины тела, во втором запросе получен 422. После каждой попытки заново проверены A, обе платформы, шесть файлов и подписи |
| Ответ после фиксации B потерян | Один POST, результат клиенту неизвестен. Повтор `veruna-pack publish "$dir" --staging` на том же SHA с теми же файлами и notes дал 200. Не пересобирать |
| Та же версия с другими notes или именем файла | В `smoke` 409. Остановиться. Не изменять версию, не заменять выпуск и не досылать платформу. Повторная проверка B и истории подтверждает отсутствие дубля |
| Обрыв скачивания, чужая подпись и подмена кэша | В тестах SDK отказ до применения, временные файлы очищаются по принадлежности. Сеанс с установленной A не проведён |
| До выхода и во время замены | В SDK реальный отказ запуска не вернул ExitRequired. Отдельный успешный старт регистратора подтвердил только аргументы. Для Mac проведён отдельный отказ записи и повтор UpdateMac. Windows требует VM |
| Сервер снова предлагает A установленной B | Проверено в тесте SDK `current_older_and_no_target`. Повтор на установленной B не проведён |

Для проверки совместимости отдельно использован установленный ранее `veruna-pack 0.8.0` без команды публикации. Новый CLI проверил собранный старой версией локальный Windows-комплект с синтетическим PE и настоящим vpk. Старый CLI проверил новый локальный комплект Фывы для Mac. Установленный CLI не заменялся.

Для повтора автоматических проверок из корня VerunaPack с заполненными кэшами выполните команды ниже.

```bash
export CARGO_NET_OFFLINE=true
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
git diff --check
cargo test --locked --test native -- --ignored
scripts/check-fyva-velopack.sh "$fyva" "$rev"
cargo test --locked --manifest-path "$sdk/Cargo.toml" --lib
(
  cd "$work/Fyva test"
  cargo test --locked --workspace
  cargo test --locked --manifest-path desktop/runtime/Cargo.toml --lib
  ./run.sh --build-only
)
```

В VerunaPack прошли 78 модульных тестов и один тест CLI, отдельно прошли пропускаемые обычным запуском тест vpk и `publish::tests::loopback`. Форматирование, Clippy и проверка пробелов прошли. В SDK прошли 26 тестов, в runtime — 8. Прошли также тесты рабочего пространства Фывы и повтор локальной сборки без ключа после `verify`. Для проверки A с готовым B на Mac после раскрытия pkg скриптом подписей используйте тест старта.

```bash
appA=$(find "$work"/check-0.2.0.*/pkg -path '*/Fyva.app/Contents/MacOS/Fyva' -print -quit)
python3 "$work/Fyva test/tests/updates/native_startup.py" "$appA" 0.2.0 \
  --pending "$work/Fyva test/releases/0.2.1/Fyva-0.2.1-osx-universal-full.nupkg"
```

Для повторения проверки менеджера с настоящим пакетом B в изолированном кэше на Mac ожидаемый каталог фикстуры можно собрать отдельно.

```bash
fixture=$(mktemp -d)
mkdir "$fixture/releases"
ln -s "$work/Fyva test/release" "$fixture/release"
ln -s "$work/Fyva test/releases/0.2.1" "$fixture/releases/0.2.1-macos-universal"
VERUNA_FYVA_MAC_TEST_COPY="$fixture" cargo test --locked --manifest-path "$sdk/Cargo.toml" \
  --lib tests::http::mac_app_uses_the_process_locator_and_isolated_cache -- --exact --nocapture
```

### Повтор отказов на установленных клиентах

Повторите `serve` и шаги приёмки на отдельных снимках VM. Сохраните ответы A до публикации B только в закрытой тестовой сети. Для проверки понижения на B отдайте через управляемый прокси **только тестовому клиенту** сохранённый манифест A и её исходные ответы. Сверьте отсутствие предложения, nupkg и смены PID. Удалите правило и снова выполните `check 0.2.1`. Никогда не меняйте уже опубликованные файлы.

На A по одному оборвите выдачу nupkg, подайте JSON с чужой подписью и повредите копию в кэше VM между скачиванием и подтверждением. После каждой попытки проверьте прежний PID и хеш A через `fyva-installed.py 0.2.0`. Выключите имитацию сбоя. Для повреждённого кэша штатно завершите Фыву, дождитесь остановки обновлятора. В каталоге пакетов, указанном Velopack, переместите в карантин только обычный файл с именем из проверенного JWS. При ссылке, перенаправленном каталоге или неизвестном расположении остановитесь. Запустите A из установки и повторите проверку, скачивание и подтверждение. Это сценарий проверки, факт восстановления клиента требует наблюдения в VM.

Отдельно в VM со снимком запретите тестовой политикой запуск обновлятора и проверьте, что при подтверждении A не завершается. На другом снимке разрешите запуск, создайте отказ записи во время замены и зафиксируйте, какая версия реально запускается после выхода A. Верните штатные права. Если сохранилась A, повторите обновление. Если приложение не запускается, на копии снимка проверьте установку того же проверенного установщика поверх повреждённой версии без удаления данных. Заново подтвердите версию, разрешения, настройки и счётчик. До такого прогона этот способ ремонта не подтверждён. Возврат VM к снимку не доказывает откат Velopack.
