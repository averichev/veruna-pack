# Стабильный выпуск Фывы

`build` работает локально. Отправка требует отдельного решения владельца о конкретных версии и SHA-256. Не добавляйте её в push, создание тега, PR или повтор задания. [Фактические результаты](fyva-updates-06.md) ведите отдельно от этой инструкции.

## До сборки

1. У владельца Releases подтвердите домен `https://app.releases.veruna.systems` и приложение `fyva` со статусом `active` и видимостью `public`. В панели откройте «Приложения → Фыва», проверьте slug, статус и публичный доступ. Только владелец меняет настройки. Для отдельного запуска отправки ему понадобится токен **этого приложения** из «Настройки → Публикация из CLI». Стенд использует другой секрет.
2. Проверьте анонимный GET. При 404 остановитесь и проверьте приложение, видимость и маршрут прокси. Первый выпуск возможен только при корректном манифесте v2 с пустой выдачей и пустой историей. Проверьте `download.public_base_url` либо передачу `Host` и `X-Forwarded-Proto: https` от доверенного прокси. Согласуйте с оператором лимит тела больше суммы шести файлов с запасом на multipart, ограничения каждого файла и таймауты запроса. Для POST исключите перенаправление и повторы на прокси. Клиент ограничивает соединение 10 с, чтение и запись по 60 с на операцию, весь запрос 30 минутами.
3. В чистой копии Фывы на утверждённом коммите проверьте `release.toml`, `release/identity.json` и `release/updates.toml`. Для первичной настройки следуйте `release/README.md` в Фыве. Сверьте UUID, JWK и его `kid`, `fyva`, `Fyva`, `local.fyva.Fyva`, каналы `osx-universal` и `win-x64` с последним доверенным комплектом. Тестовые ключи и `prepare-fyva-test.sh` для production исключены.
4. На чистых Mac и Windows сначала завершите [A → B на изолированном HTTPS](fyva-updates-05.md#настоящий-https-и-две-чистые-машины). Получите два отчёта после выхода A и автоматического запуска B по [проверке процесса](#контроль-установки-и-обновления). Передайте их по доверенному каналу как `staging-macos.json` и `staging-windows.json` в каталог издателя. Сверьте версию B, хеши и пути с проверенными пакетами, PID и действия в меню. После изменений упаковки или подписи повторите опыт. Отчётам доверяет оператор, произвольный файл из обменного каталога доказательством не служит.

```bash
curl -q -fsS --proto '=https' --max-time 30 'https://app.releases.veruna.systems/fyva/manifest.json?limit=1'
```

На обеих ОС проверьте TLS библиотекой клиента. В отдельную копию `veruna-desktop-updates` на ревизии из `desktop/runtime/Cargo.toml` скопируйте `scripts/fyva-tls.rs` как `examples/fyva-tls.rs`. В ней выполните `cargo run --locked --example fyva-tls -- --production` без токена. Не отключайте проверку сертификатов. Запросы к серверу и действия в браузере выполняются отдельно от автотестов.

## План на Mac

Нужны macOS, Xcode, обе Rust-цели Mac, Git с полной историей и тегами, Python 3.11+, .NET и vpk 1.2.161. `pack` и `fyva` — абсолютные пути к VerunaPack и чистой Фыве. `vault` — постоянный защищённый каталог издателя вне Git. У всех заданий издателя один журнал и блокировка. В CI используйте общую группу `fyva-production` с `cancel-in-progress: false` и ручным допуском задания. Запретите конкурентные отправки из панели.

```bash
set -euo pipefail
umask 077
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE VERUNA_STAGING_ORIGIN
cd "$pack"
cargo build --release --locked
export PATH="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release:$PATH"
veruna-pack publish --help
vpk pack -H --skip-updates
vpk '[win]' pack -H --skip-updates
work=$(mktemp -d)
cd "$fyva"
test -z "$(git status --porcelain --untracked-files=all -- . ':!releases')"
export CARGO_NET_GIT_FETCH_WITH_CLI=true
cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
veruna-pack plan --platform all --json > "$work/plan.json"
field() { python3 -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]] or sys.exit(1))' "$1" < "$work/plan.json"; }
version=$(field version)
dir="$fyva/$(field release_dir)"
test "$(field source_commit)" = "$(git rev-parse HEAD)"
test "$(field delivery)" = production
field config_sha256
field changelog
git bundle create "$work/fyva.bundle" HEAD --tags
git bundle verify "$work/fyva.bundle"
```

Если версия пуста, проверьте `git log --format=%s` после последнего тега. Нужен релизный коммит согласно [правилам версии](../README.md#правила-версии-и-changelog). Проверьте видимый пользователям текст, включая ссылки, пути и секреты. Исправляйте источник до сборки. Обе машины должны иметь SSH-доступ к приватной библиотеке для `cargo fetch`.

Однократно скопируйте [шаблон](../examples/fyva.production.toml.example) в `"$vault/publisher.toml"`. Заполните его по независимым данным владельца. Закрепите `config_sha256` после сверки трёх публичных файлов. Не обновляйте значения автоматически из нового плана. Не давайте группе и остальным запись в файл и каталог. Задайте `export VERUNA_PRODUCTION_CONFIG="$vault/publisher.toml"`. На Mac CLI дополнительно ограничивает адрес известным HTTPS origin.

## Windows x64

На чистом MSVC-хосте в Developer PowerShell x64 нужны SignTool, Python 3.11+ и Rust MSVC. Передайте только `fyva.bundle`, `plan.json` и проверенные скрипты. Пути `$exchange` и `$pack` задайте локально. `$thumb` и `$timestamp` — доверенный отпечаток издателя и адрес разрешённой HTTPS-службы меток времени. Сертификат с доступным ключом остаётся на подписывающей машине.

```powershell
$plan = Join-Path $exchange 'plan.json'
$p = Get-Content -Raw -Encoding UTF8 $plan | ConvertFrom-Json
git clone -c core.autocrlf=false --no-checkout (Join-Path $exchange 'fyva.bundle') (Join-Path $exchange 'Fyva source')
if ($LASTEXITCODE) { throw 'clone' }
Set-Location (Join-Path $exchange 'Fyva source')
git checkout --detach $p.source_commit
if ($LASTEXITCODE) { throw 'checkout' }
$env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'
cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
if ($LASTEXITCODE) { throw 'fetch' }
$stage = Join-Path $exchange 'Windows stage'
& "$pack\examples\fyva-windows-stage.ps1" -Production -Plan $plan -Output $stage -SignThumbprint $thumb -TimestampUrl $timestamp
```

Верните `Windows stage` с `stage.json` и `payload/fyva.exe`. Подпись и метка времени предшествуют подсчёту SHA-256. Сохраните исходный каталог и план для сравнения с nupkg. Путь из `--windows-stage` доверенный. JSON выявляет ошибку при переносе и не удостоверяет происхождение файла.

## Упаковка и подписи

В защищённой сборочной сессии на Mac задайте `FYVA_SIGN_IDENTITY` как SHA-1 сертификата Developer ID Application, `VERUNA_MACOS_INSTALLER_IDENTITY` как точное имя Developer ID Installer той же команды, `VERUNA_MACOS_NOTARY_PROFILE` как профиль Keychain, разрешённый для [нотариализации Apple](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution). Используются [параметры macOS](https://docs.velopack.io/reference/cli/content/vpk-osx) `--signAppIdentity`, `--signInstallIdentity` и `--notaryProfile`. После упаковки проверяются билет PKG, Gatekeeper, Team ID и сертификаты обеих архитектур, сверяются файлы .app в обоих контейнерах.

`VERUNA_WINDOWS_SIGNER` указывает на исполняемый адаптер издателя на Mac с абсолютным путём без пробелов. Через [параметры Windows](https://docs.velopack.io/reference/cli/content/vpk-windows) `--signTemplate` и `--signParallel 1` он получает один путь, подписывает файл на месте и возвращает 0 только после успешной проверки. `--signExclude` сохраняет подписанный `fyva.exe`. Для ключа на Windows адаптер должен синхронно передать каждый из `Squirrel.exe`, `Fyva_ExecutionStub.exe` и Setup на согласованную машину, дождаться `signtool.exe sign /fd SHA256 /sha1 $thumb /tr $timestamp /td SHA256 $file`, затем `signtool.exe verify /pa /all /v /tw $file` и вернуть результат по защищённому каналу. Не передавайте ключ или пароль. Путь, транспорт и доступ к аппаратному ключу задаёт издатель. При отсутствии инфраструктуры остановитесь до сборки. Подписывать готовый выпуск задним числом нельзя.

```bash
cd "$fyva"
unset RELEASES_TOKEN VERUNA_STAGING_ORIGIN
export VERUNA_PRODUCTION_CONFIG="$vault/publisher.toml"
# В этом процессе хранилище секретов задаёт FYVA_SIGNING_KEY (путь к PKCS#8)
# и при необходимости FYVA_KEY_PASSPHRASE. Трассировка shell выключена.
veruna-pack build --platform all --windows-stage "$work/Windows stage"
unset FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
veruna-pack verify "$dir" --platform all
```

На Windows поместите **копию** девяти файлов в `$directory`, укажите отдельный закрытый каталог `$reports`. Исходные `$plan` и `$stage` те же. Выполните [проверку SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/using-signtool-to-verify-a-file-signature).

```powershell
& "$pack\scripts\fyva-authenticode.ps1" -Production -Directory $directory -Version $p.version -Stage $stage -Plan $plan -Thumbprint $thumb -Reports $reports
```

Передайте проверенный `<digest>.windows.json` напрямую в `vault`. Принимаются четыре хеша, доверенный издатель, действительные подписи и метки времени. Отчёт `<digest>.macos.json` создаётся при сборке. Оба отчёта привязаны к комплекту. JSON отчётов не содержит самостоятельной цифровой подписи. Храните их с тем же контролем доступа, что и доверенные настройки.

## Согласование и сохранение

```bash
veruna-pack publish "$dir" --dry-run --json > "$work/preview.json"
veruna-pack publish "$dir" --check-remote --json > "$work/remote.json"
python3 -m json.tool "$work/preview.json"
python3 -m json.tool "$work/remote.json"
digest=$(shasum -a 256 "$dir/SHA256SUMS" | cut -d' ' -f1)
test "$(git rev-parse "v$version^{commit}")" = "$(field source_commit)"
archive="$vault/$version-$digest"
mkdir "$archive"
cp -R "$dir" "$archive/files"
cp "$work"/{plan,preview,remote}.json "$archive/"
git bundle create "$archive/source.bundle" HEAD --tags
git bundle verify "$archive/source.bundle"
veruna-pack verify "$archive/files" --platform all
```

Проверьте `can_publish`, `signatures`, `source_commit`, `config_sha256`, `notes`, шесть записей `release.artifacts`, имена `parts` и SHA-256 точных байтов `SHA256SUMS`. Девять файлов остаются неизменными. Владелец согласует V, digest и снимок `<digest>.before.json`. В состоянии `upgrade` сохраните проверенные ссылки и подготовьте предыдущую версию P на обеих системах. `first` требует подтверждения первого выпуска владельцем. При `published` переходите сразу к контролю выдачи. `historical` означает, что V уже в истории и актуальна другая версия. При любом конфликте остановитесь. Если состояние сервера изменилось, архивируйте предыдущий снимок, заново выполните проверку и запросите новое согласование.

## Отдельное действие владельца

Только в защищённом запуске загрузите `RELEASES_TOKEN` из хранилища и передайте два **уже согласованных** значения. Не вычисляйте их заново в задании отправки. Не включайте трассировку. Наличие токена без явных флагов ничего не публикует.

```bash
veruna-pack publish "$dir" --production --confirm-version "$version" --confirm-sha256 "$digest" --json
```

Из закрытой проверенной копии отправляются `release` и шесть файлов одним запросом. Сервер получает `installer/pkg`, `installer/exe` и по `archive/json` и `archive/nupkg` на цель. Внутри JWS используется `darwin-universal`, как в Releases. `macos-universal` входит в локальное имя JSON. `release.json`, `CHANGELOG.md` и `SHA256SUMS` остаются локальными. Текст примечаний передаётся в `notes`.

## Только чтение и восстановление

Начинайте в новой сессии на исходном коммите. Сохраните `VERUNA_PRODUCTION_CONFIG` и журнал. Для восстановления без пересборки клонируйте `git clone --no-checkout "$archive/source.bundle" "$work/review"`, выполните `git -C "$work/review" checkout --detach "v$version^{commit}"`, перейдите туда и задайте `dir="$archive/files"`. Сверьте digest с сохранённым. Локальный аннотированный тег и его история находятся в bundle. Публиковать тег на GitHub не требуется.

```bash
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE VERUNA_STAGING_ORIGIN
veruna-pack verify "$dir" --platform all
veruna-pack publish "$dir" --check-remote --json
# После состояния published. Нужен локальный SDK на закреплённой ревизии, зависимости Cargo в кэше,
# Chrome for Testing и playwright-core из NODE_PATH.
python3 -Bu "$pack/scripts/fyva-releases.py" audit "$dir" --sdk "$sdk" --chrome "$chrome"
```

Независимый аудит скачивает шесть файлов в новый временный каталог, проверяет 307 по обоим `latest`, байты и `verify_fixture` обеих платформ с локальным `identity.json`. Свежий Chromium открывает копию сайта из коммита с неизменёнными ссылками, проверяет CORS, версию, размер и загрузки. Дополнительно повторите проверку на развёрнутом сайте в чистом профиле браузера.

| Событие | Действие |
| --- | --- |
| 201 или 200 | Сохраните `<digest>.receipt.json` и `fyva-V.status.json`. Первый содержит код, ID и время, второй также origin, коммит и digest. Сопоставьте квитанции по ID и времени. |
| Потеря ответа, таймаут, 5xx | Статус `unknown`. Сначала `--check-remote`. Команда просматривает историю по V, включая старые записи. Совпавший выпуск повторно не отправляется. Если записи нет и исходная ситуация не изменилась, допустим только явный повтор того же комплекта. |
| 401, 403, 413, 422 | Проверьте токен нужного приложения, HTTPS и права, затем лимиты и метаданные. Сырые ответы и токены не включайте в отчёты. |
| 409 или иное содержимое V | Остановите отправки. Нельзя менять публикацию, досылать платформу или автоматически выбирать другую версию. |
| POST принят, выдача, сайт или установка не проверены | Сохраните квитанцию. Состояние `published_unverified` требует повторить только чтение или диагностику. `public_verified` относится к выдаче, `<digest>.site.json` к проверке сайта. Установки подтверждаются отдельно. |
| Ошибка выпущенной версии | Сохраните диагностику и предыдущие прямые ссылки. Остановите автоматические попытки и подготовьте исправление с большим SemVer и той же идентичностью. Автоматического понижения версии нет. |

## Контроль установки и обновления

Для отчётов **изолированного стенда** используйте те же команды с дополнительным флагом `--staging` и каталогом B, содержащим также проверенный `release.json`. Для B подставьте `0.2.1` из стендового плана. Пример после явного перезапуска из A на каждой ОС приведён ниже. Передавайте отчёты только в защищённый каталог издателя.

```bash
python3 "$pack/scripts/fyva-installed.py" 0.2.1 "$trusted/0.2.1/Fyva-0.2.1-osx-universal-full.nupkg" --staging --after "$old_pid" > "$reports/staging-macos.json"
```

```powershell
$result = python "$pack\scripts\fyva-installed.py" 0.2.1 "$trusted\0.2.1\Fyva-0.2.1-win-x64-full.nupkg" --staging --after $oldPid
if ($LASTEXITCODE) { throw 'Staging update failed' }
[IO.File]::WriteAllText((Join-Path $reports 'staging-windows.json'), ($result -join ""), [Text.UTF8Encoding]::new($false))
```

На чистых гостевых ОС скачайте установщики кнопками сайта. Запустите установку с обычными системными защитами. Сравните хеши с одобренными файлами. Для чистой установки вызовите команды ниже без `--after`. Для обновления сначала зафиксируйте PID запущенной P. Выберите «Проверить обновления», затем «Скачать». В журнале ожидаются манифест, один подписанный JSON и один полный пакет этой ОС. Установщик клиенту не нужен. При обычном выходе до подтверждения остаётся P. Снова проверьте обновление и нажмите «Установить V и перезапустить». Передайте PID последнего процесса P. Команды читают отдельно проверенные копии nupkg.

```bash
python3 "$pack/scripts/fyva-installed.py" "$version" "$dir/Fyva-$version-osx-universal-full.nupkg" --after "$old_pid" > "$reports/macos.json"
```

```powershell
$result = python "$pack\scripts\fyva-installed.py" $p.version "$directory\Fyva-$($p.version)-win-x64-full.nupkg" --after $oldPid
if ($LASTEXITCODE) { throw 'Installation check failed' }
[IO.File]::WriteAllText((Join-Path $reports 'windows.json'), ($result -join ""), [Text.UTF8Encoding]::new($false))
```

Для каждого пути нужен один новый процесс, совпадение бинарника, версии меню и `--version`. Повторный запуск и проверка не должны снова предложить V. В TextEdit и Блокноте проверьте исправление раскладки, отмену, паузу, исключения, опечатки, двойной левый Shift, личное тестовое слово, RU/EN и расписание, на Mac также «Универсальный доступ». Изменения настроек и содержимое ввода не записывайте. На первом подтверждённом выпуске отметьте P → V как неприменимое и сохраните V для следующего обновления. Владельцам несовместимых локальных копий потребуется однократная установка с сайта.
