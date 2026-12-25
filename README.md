# veruna-pack

Команда `veruna-pack build` собирает [статический сайт](#сборка-сайта)
на Astro или HTML-страницу из `website/` и `site/`, проверяет файлы индексации
и запускает [Lighthouse](#локальная-проверка-lighthouse). Готовый сайт
сохраняется в `website-dist/`, отчёты — в `website-lighthouse/`.

В каталоге приложения `veruna-pack build` определяет версию по локальной истории Git и тегам,
собирает frontend и дистрибутивы выбранных платформ на Mac, подписывает обновления
и сохраняет комплект с changelog. После проверки ставит локальный аннотированный
тег на собранный коммит. [Локальные сборки macOS и Windows из production-профиля](#локальные-сборки-macos-и-windows-из-production-профиля)
сохраняются без тега.
Для работы подходят и репозитории без `origin`.
Профили вызывают инструменты сборки напрямую. Ни сборка, ни тег, ни
`verify` не отправляют выпуск. Для публикации готовой сборки запустите
[мастер `veruna-pack publish`](#публикация-в-релизы).
Для двухплатформенной тестовой сборки Фывы
есть отдельная [публикация на стенд](#публикация-на-стенд).
Для стабильного выпуска Фывы используйте [инструкцию издателя](docs/fyva-production.md)
и [отчёт о проверке](docs/fyva-updates-06.md).

## Установка и обновление

На сборочном Mac нужны Git с полной историей и тегами, make, rustup/Rust 1.91+
с rustfmt/Clippy и Xcode Command Line Tools. Для frontend/Tauri также нужен
Node.js с npm, совместимый с зависимостями продукта; версия выбирается автоматически.
Установка самой CLI также требует системный C toolchain (зависимости сжатия).

```sh
git clone git@github.com:averichev/veruna-pack.git
cd veruna-pack
make update
```

Добавьте каталог установки в PATH своей оболочки:

- **zsh/bash:** выполните `export PATH="$HOME/.local/bin:$PATH"` и сохраните
  эту строку в `~/.zshrc` / `~/.bashrc` соответственно.
- **fish:** выполните один раз `fish_add_path "$HOME/.local/bin"`;
  fish сохранит настройку для следующих сеансов.

Проверьте установку командой `veruna-pack --version`.
CLI устанавливается из каталога **утилиты**, а `veruna-pack build` запускается
из каталога **продукта**. Для [native-desktop](#тестовый-профиль-native-desktop-для-фывы) требуется явный `release.toml`.

Для обновления в копии **утилиты**:

```sh
git pull --ff-only
make update
```

`make update` собирает и переустанавливает CLI из текущей рабочей копии в
`~/.local/bin`, даже если номер версии CLI не изменился. Для локальных изменений
достаточно одной этой команды; она не выполняет `git pull`. Другой каталог
установки: `make update PREFIX="$HOME/my-tools"` — бинарник окажется в его `bin/`.

Для Linux в профиле standalone нужны Zig и cargo-zigbuild 0.23.0. Для Windows по умолчанию используется MinGW-w64.
Следующие команды готовят Mac для всех трёх платформ.

```sh
xcode-select --install
brew install zig mingw-w64
cargo install --locked --version 0.23.0 cargo-zigbuild
rustup target add --toolchain stable aarch64-apple-darwin \
  x86_64-unknown-linux-musl x86_64-pc-windows-gnu
```

Если нативные зависимости приложения поставляются для MSVC, задайте
`windows_abi = "msvc"` в секции `[rust]` профиля. Установите LLVM,
`cargo-xwin` и цель `x86_64-pc-windows-msvc` в выбранный Rust toolchain.
VerunaPack использует `cargo xwin build` со статическим CRT. Нативные
библиотеки такого проекта также должны поддерживать статический CRT (`/MT`).

Linux собирается статически через Zig/musl, macOS — через Apple SDK. Для Tauri нужны `brew install sevenzip` (7zz читает
метаданные AppImage и проверяет приложение внутри NSIS), Docker Desktop с Buildx и работающим
Linux VM, а также `aarch64-apple-darwin` и `x86_64-apple-darwin` в выбранном
toolchain. Docker собирает Linux amd64 на Ubuntu 22.04; Windows x64 собирается
в нативном Linux-контейнере через cargo-xwin 0.23.1 и NSIS. cargo-xwin собирается
с поддерживаемым native-tls backend для получения SDK Microsoft. UTF-8 локаль
сохраняет кириллицу в именах Windows-приложения при работе NSIS. Образ CLI содержит
описание этих сборок (Rust 1.91.1, выбранная версия Node.js); в продукт его копировать не нужно.
Версию Rust контейнера можно задать через `tauri.docker_rust_version`.
Первое заполнение SDK, образов, npm и Cargo cache требует сети и места на диске.
Microsoft SDK используется на условиях его лицензии, как в прежнем процессе.
Продукт должен фиксировать Tauri CLI в package-lock.json.

## Сборка сайта

В каталоге сайта или его подкаталоге выполните `veruna-pack plan`, затем
`veruna-pack build`. Команды `plan` и `plan --json` показывают сборщик,
исходный и выходной каталоги без установки зависимостей.

VerunaPack читает **текущие файлы на диске**, включая незакоммиченные правки.
Сборка не меняет `node_modules/` и `dist/` проекта, не ставит теги и не публикует
сайт. Для зависимостей используются Node.js и npm во временном каталоге.
При первом запуске может потребоваться сеть.

Оставляйте в `website-dist/` только результат сборки. При успешной пересборке
каталог заменяется целиком. Служебный `.gitignore` помечает его для замены
и исключает из Git. Если сборка завершится ошибкой, предыдущая версия сохранится.

### Публичный адрес и SEO

С версии 0.14.0 для сайта с настроенным `PUBLIC_SITE_URL` достаточно
`veruna-pack build`. Проверить адрес и его источник до сборки можно командой
`veruna-pack plan`. В `plan --json` за это отвечают поля `public_site_url`
и `public_site_url_source`.

VerunaPack использует первое непустое значение в следующем порядке.

1. Переменная окружения `PUBLIC_SITE_URL` при запуске команды.
2. Файлы `.env.production.local`, `.env.production`, `.env.local` и `.env`
   в каталоге сайта. Из них сборщику передаётся только `PUBLIC_SITE_URL`.
3. Присваивание в `scripts.release`, затем в `scripts.build` из `package.json`.
   Поддерживаются прямой адрес и значение по умолчанию вида
   `PUBLIC_SITE_URL=${PUBLIC_SITE_URL:-https://example.org}`. Скрипты при поиске
   адреса не запускаются, команды и ссылки на другие переменные не вычисляются.

Для нового проекта достаточно строки `PUBLIC_SITE_URL=https://example.org`
в файле `.env.production` со своим доменом. Для разовой смены адреса выполните
`PUBLIC_SITE_URL=https://example.org veruna-pack build`. Указывайте только
корневой адрес сайта.

С версии 0.15.0 после сборки HTML или Astro VerunaPack проверяет директивы
в `robots.txt`, структуру XML и абсолютные адреса в `sitemap.xml` или
`sitemap-index.xml`. Файлы проекта имеют приоритет. Если вместо них записан
HTML, повреждён XML или в `<loc>` указан относительный путь, сборка прервётся
до замены `website-dist/`.

Если карты нет, сборщик использует `PUBLIC_SITE_URL` или полный корневой
`canonical` из готовой главной страницы. Он собирает адреса по HTML-файлам,
учитывает `canonical` страниц и пропускает дубликаты, страницы с `noindex`,
перенаправления через `meta refresh`, страницы ошибок 404 и 500.
Без известного домена сборщик выводит подсказку и пропускает создание карты.
Если нет `robots.txt`, он создаёт файл с `Allow: /` и добавляет ссылку на карту,
когда известны домен и имя файла. Для ограничения обхода задайте свои правила
в `robots.txt` проекта.

### Локальная проверка Lighthouse

| Команда | Какие страницы проверяются |
| --- | --- |
| `veruna-pack build` | Все HTML-страницы в мобильном режиме, кроме 404 и 500 |
| `veruna-pack build --lighthouse desktop` | Те же страницы на компьютере |
| `veruna-pack build --lighthouse both` | Каждая страница в обоих режимах |
| `veruna-pack build --lighthouse off` | Только сборка и проверка файлов индексации |

Для Lighthouse нужны Node.js 22.19+ с npm и установленный Chrome или Chromium.
При нестандартной установке укажите путь к браузеру в `CHROME_PATH`.
VerunaPack подбирает Node.js для аудита отдельно от сборки и устанавливает
зависимости во временном каталоге. Браузер выполняет JavaScript страницы,
разрешая сетевые запросы только к локальному серверу сборки.

В терминале видны четыре оценки, замечания по JavaScript, цепочкам запросов,
контрасту и SEO. Некоторые замечания возможны и при 100 баллах.
В `website-lighthouse/summary.json` сохраняются результаты по адресам,
а в `mobile/` и `desktop/` внутри этого каталога — полные HTML-отчёты
с той же структурой путей, что и у сайта. Каталог отчётов заменяется целиком
при следующей проверке и исключён из Git. Путь к нему виден в `plan --json`
в поле `lighthouse_dir`.

Замечания и сбои Lighthouse не отменяют готовую сборку. При пропуске аудита
или ошибке запуска в каталоге могут остаться отчёты предыдущей проверки.
На хостинг загружайте только содержимое `website-dist/`. После размещения
проверьте, что сервер отдаёт по `/robots.txt` текст с правилами, а по адресу
карты — XML. Локальная проверка не учитывает настройки хостинга.

### Сайт на Astro

С версии 0.13.0 VerunaPack распознаёт проект по `package.json` и
`astro.config.ts`, `.mts`, `.js` или `.mjs` в одном каталоге. В корне
Git-репозитория имя каталога произвольное. Готовый `index.html` в исходниках
и профиль `release.toml` для сайта не нужны.

```sh
veruna-pack build
```

Для сборки нужны Git и `package-lock.json` или `npm-shrinkwrap.json` в каталоге
сайта. VerunaPack копирует рабочие файлы из списка Git, включая новые файлы
вне правил игнорирования. Корневые `.env*`, `.astro/`, `node_modules/`, `dist/`,
`website-dist/` и `website-lighthouse/` в копию не попадают. Версия Node.js подбирается по
`engines.node` проекта и зависимостей.

VerunaPack выполняет `npm ci --ignore-scripts` и запускает установленный
из lock-файла `astro build`. Запускайте сборку только в доверенных проектах,
поскольку Astro выполняет код сайта и его интеграций. Скрипты `build` и
`release` из `package.json` не вызываются. VerunaPack передаёт найденный
`PUBLIC_SITE_URL` в Astro до загрузки конфигурации. За формирование canonical,
Open Graph и JSON-LD отвечают шаблоны и интеграции самого проекта.

В `website-dist/` попадёт весь результат Astro, включая вложенные страницы,
ресурсы и файлы, созданные интеграциями. Оптимизацию выполняет сам проект.
Для статической сборки необходима главная страница `index.html` в результате.

### Одностраничный HTML-сайт

Откройте каталог с `index.html` и выполните `veruna-pack build`.
Так можно собрать оба сайта из родительского каталога проектов.

```sh
(cd Фыва/website && veruna-pack build)
(cd Релизы/site && veruna-pack build)
```

| Исходники | Что разместить на хостинге |
| --- | --- |
| `Фыва/website/` | содержимое `Фыва/website-dist/` |
| `Релизы/site/` | содержимое `Релизы/website-dist/` |

Подойдёт и другой одностраничный сайт в каталоге `site/` или `website/`.
Если сам сайт является корнем Git, `website-dist/` появится внутри него.
Из корня приложения или с явным `--config` по-прежнему собирается приложение.

Для HTML-сайта нужны Node.js 20.19+ и npm. VerunaPack выбирает совместимую
версию Node.js и устанавливает инструменты по встроенному lock-файлу.
Скрипты из `package.json` сайта не запускаются.

В `website-dist/` попадают страница и её локальные ресурсы.
CSS минифицируется и встраивается в страницу. Сборщик объединяет импорты
JS-модулей и встраивает небольшие модули. Обычные скрипты минифицируются
отдельно с сохранением `defer` и `async`. Ссылки на файлы в HTML и CSS
получают хеши содержимого. Для крупных растровых изображений создаются
варианты WebP, для `<picture>` без собственных `<source>` также AVIF.

**Ширина картинок определяется автоматически.** Для обычного изображения
достаточно `src` и `alt`. Сборщик добавит недостающие `width` и `height`
по файлу. Если у картинки несколько вариантов, он измерит её ширину в
вёрстке и запишет `sizes` рядом с `srcset` в готовом HTML.

```html
<img src="assets/photo.webp" alt="Вид на горы">
```

Для измерения нужен установленный Chrome или Chromium. При нестандартной
установке задайте `CHROME_PATH` с путём к исполняемому файлу. Сборщик
открывает временную копию страницы без доступа к сети и без выполнения JS
сайта. Он проверяет ширины окна от 320 до 3840 CSS-пикселей, в том числе
по обе стороны границ `@media`. По замерам он подбирает приближённые
правила для каждой картинки, даже если один файл вставлен в разных местах.

Если браузер недоступен, сборка продолжается с предупреждением.
Для неизмеренных картинок используется ширина окна с ограничением по
ширине файла. Для особых случаев, например когда ширину меняет JS, можно
указать `sizes` или `data-sizes` вручную. Явные значения имеют приоритет.
Готовые `srcset` и `<picture>` с собственными `<source>` сохраняются.

Это сборка статического HTML с локальными CSS, JavaScript и изображениями.
Ссылки, вычисляемые во время выполнения JS, другие HTML-страницы и npm-импорты
сборщик не обходит.

Если найден `PUBLIC_SITE_URL`, сборщик записывает этот HTTPS-адрес в `canonical`.
Собственные `robots.txt`, `sitemap.xml` и `_headers` в исходниках имеют приоритет.

Для хостинга подготовлены правила кеширования в `_headers` и сжатые копии
крупных текстовых ресурсов `.br` и `.gz`. Если хостинг не применяет их
автоматически, настройте сжатие и кеширование на сервере. Итоговую оценку
PageSpeed Insights проверяйте после размещения сайта. Сборщик не отправляет
страницы на проверку.

## Подключение проекта

Из каталога продукта выполните:

```sh
veruna-pack plan
veruna-pack build
```

Для standalone и Tauri можно обойтись без `release.toml`. CLI определяет
приложение и параметры по существующим манифестам. `plan` читает проект и Git, не открывает закрытых
ключей, не собирает приложение и не создаёт файлов. `plan --json` возвращает
те же данные с полем `changelog`. Можно добавить две цели в Makefile:

```makefile
.PHONY: release release-plan

release:
	veruna-pack build

release-plan:
	veruna-pack plan
```

Параметры по умолчанию:

| Параметр | Откуда берётся |
| --- | --- |
| Корень | Git-репозиторий, включая запуск из подкаталога |
| Приложение | Корень, его непосредственные подкаталоги, `apps/*`, `crates/*`, `packages/*` |
| Профиль | Tauri, если у выбранного приложения есть `src-tauri/tauri.conf.json`, иначе standalone для исполняемого пакета Cargo |
| Rust binary | `package.default-run` или выбор из исполняемых целей Cargo |
| Имя файлов (`slug`) | Имя Rust binary; для Tauri — `package.name` из `src-tauri/Cargo.toml`; в нижнем регистре |
| Доступные платформы | Linux x86_64, Windows x86_64, macOS aarch64 для standalone / Universal для Tauri |
| Frontend | `frontend/package.json`, затем `app/package.json` с `scripts.build`; для Tauri — `app/package.json` |
| Node.js | Совместная проверка `engines.node` в `package.json` и зависимостях из lock-файла; выбор из установленных версий в PATH, nvm или fnm |
| Rust toolchain | `stable` |

Из каталога приложения или его подкаталога `build`, `plan` и `verify` выбирают
ближайшее приложение с учётом `profile` и `exclude`. Из корня смешанного
монорепозитория меню показывает и Tauri-приложения, и исполняемые Rust-пакеты.
Если в репозитории только Rust-приложения, запуск из корня Git выбирает
корневой исполняемый пакет, когда он есть.
Если у выбранного Rust-пакета несколько исполняемых файлов, выберите нужный
для релиза. Tab и ↓ перемещают выделение вперёд, Shift+Tab и ↑ возвращают назад.
Enter подтверждает, Esc отменяет команду.
Если бинарник называется так же, как пакет, мастер подсветит его первым.
Выбор действует до конца команды, включая сборку из Git snapshot.

При перенаправлении ввода или вывода, в CI и для `plan --json` CLI при
неоднозначном выборе приложения или бинарника выводит варианты и завершает команду с ошибкой.
В пределах одного профиля постоянный выбор приложения задаётся через `app` в `release.toml`,
бинарника — через `rust.binary` в том же файле или `package.default-run`
в `Cargo.toml`.

Если доступны несколько платформ, перед сборкой в терминале появляется вопрос
«Для какой платформы собрать приложение?». Выберите одну платформу стрелками
и нажмите Enter. По умолчанию выделен пункт «Все платформы». Если в `targets`
указана единственная платформа, сборка сразу использует её.

Для запуска из скрипта укажите платформу явно, например
`veruna-pack build --platform windows`. Параметр принимает `linux`, `windows`,
`macos` или `all` и учитывает список `targets`. В CI и при перенаправлении
ввода или вывода по умолчанию собираются все настроенные платформы.
Команда `veruna-pack plan --platform windows --json` покажет файлы для Windows.

Frontend выполняет `npm ci` (нужен `package-lock.json` или `npm-shrinkwrap.json`) и
`npm run build` один раз перед сборкой выбранных целей Cargo с `--locked --release`.
Перед сборкой CLI читает `engines.node` из `package.json` приложения и его
родительских каталогов внутри Git, а также из ближайшего `package-lock.json`
(или `npm-shrinkwrap.json`, если он есть). Учитываются и devDependencies;
optional-пакеты для платформ, на которых npm не запускается, пропускаются.
Совместимый текущий Node.js сохраняется; иначе выбирается самая новая совместимая
установка из PATH, nvm или fnm. Все вызовы npm и их дочерние процессы получают
выбранный Node.js; Docker Tauri использует ту же точную версию. Если требования
не заданы, используется текущая установка без фиксированного минимума VerunaPack.
Если подходящей установки нет, CLI показывает проверенные версии и требования
зависимостей. Установите совместимый Node.js через nvm/fnm и повторите сборку.
Версия передаётся в `VITE_APP_VERSION`, `VERUNA_RELEASE_VERSION` и для standalone
в `<BINARY>_RELEASE_VERSION`: имя binary переводится в верхний регистр,
дефисы заменяются подчёркиваниями. Rust-приложение должно читать эту переменную
в build.rs и использовать одну константу версии в CLI/API; MockPort уже
выполняет этот контракт. Другое имя задаётся через `rust.version_env`.
Базовая версия берётся из Cargo, включая локальный `[workspace.package].version`.

MockPort работает без `release.toml`: постоянная идентичность и публичный ключ
берутся из существующего `release.config.json` рядом с Cargo.toml. Это данные
продукта для обновлений. Закрытый ключ: `<BINARY>_SIGNING_KEY` либо
`~/.<slug>-signing/publisher.private.pem`; пароль: `<BINARY>_KEY_PASSPHRASE`.

Для нестандартных параметров добавьте `release.toml` в корень Git.
Достаточно указать только отличия, например для «Моего Хоста»
([файл](examples/moy-host.release.toml)):

```toml
slug = "moy-host"
exclude = ["vpn-manager"]
[signing]
private_key_file = "~/.tauri/host-util.key"
```

Другие переопределения: `rust.features = ["feature"]`, `frontend.version_env`,
`frontend.enabled = false`, `targets` и параметры подписи.
Для выпуска только под Linux x86-64 задайте в корне TOML
`targets = [{ os = "linux", arch = "x86_64" }]`. По умолчанию доступны Linux, Windows и macOS.
Таблицы дополняются по полям, списки заменяются целиком. Неизвестные поля и
ошибочный TOML останавливают запуск. Полные конфигурации прежнего формата
поддерживаются, включая проверку ранее созданных выпусков.

### Несколько профилей выпуска в одном репозитории

Например, корневой `release.toml` может собирать сервер из `crates/server`,
а `apps/client/release.toml` — настольный клиент. Начиная с 0.4.0 команда
`veruna-pack build` в корне покажет в терминале оба приложения с путями к профилям.
После выбора приложения появится выбор его платформ, если их несколько.
С версии 0.8.0 сервер и клиент можно собирать параллельно. Запустите по одной
команде в двух терминалах из корня репозитория.

```sh
# Терминал сервера
veruna-pack build --config release.toml --platform all

# Терминал клиента
veruna-pack build --config apps/client/release.toml --platform all
```

Из каталога клиента можно выбрать одну платформу.

```sh
cd apps/client
veruna-pack plan --platform macos
veruna-pack build --platform macos
```

Из каталога приложения или его подкаталогов действует ближайший `release.toml`.
Для вложенного профиля `app` по умолчанию указывает на каталог этого профиля.
Явные пути в TOML по-прежнему отсчитываются от корня Git, а `tauri.release_config` —
от каталога приложения. Профили выбираются целиком, у каждого свои цели и ключи.
В корне без интерактивного терминала, в CI и для `plan --json` укажите `--config`,
если доступно несколько профилей.

Первый выпуск на коммите фиксирует общую версию в теге `vX.Y.Z`. Следующие
профили сохраняют собственные примечания с учётом `exclude` и используют ту же
версию и аннотацию тега. Если из-за разных настроек профили рассчитали разные
версии, вторая сборка остановится перед публикацией. Повторите её команду
`build`, чтобы собрать уже закреплённую версию.

С версии 0.5.0 поле `release_group` в корне профиля задаёт подпапку внутри
`releases/`. Например, в корневом `release.toml` укажите `release_group = "server"`,
а в `apps/client/release.toml` — `release_group = "desktop"`. Для версии 1.2.3
полный серверный комплект попадёт в `releases/server/1.2.3/`, полный настольный —
в `releases/desktop/1.2.3/`, а отдельная сборка macOS Universal —
в `releases/desktop/1.2.3-macos-universal/`. Имя группы выбирает автор профиля.
Допустимы ASCII-буквы, цифры, дефис и подчёркивание. Имена файлов основного
приложения по-прежнему задаёт `slug`. Поле `release_dir` в `plan --json`
содержит путь от корня Git.

Без `release_group` при нескольких профилях новые комплекты
получают имена каталогов `releases/<slug>-<версия>/` или
`releases/<slug>-<версия>-<os>-<arch>/` для отдельной платформы.
Укажите разные `slug` для независимых продуктов с одинаковым именем пакета.
Уже собранный комплект прежнего формата CLI узнаёт по приложению в `release.json`
и проверяет на месте. Для `verify` достаточно пути к каталогу выпуска, если его
манифест однозначно соответствует одному из профилей репозитория. При переходе
на группу перенесите готовый каталог целиком, например из
`releases/client-1.2.3-macos-universal/` в `releases/desktop/1.2.3-macos-universal/`.
Проверьте новый путь командой `verify` на исходном коммите выпуска.

### Дополнительные файлы standalone-выпуска

Если вместе с основным бинарником нужны другие исполняемые файлы или архивы,
перечислите их в профиле. Пример для произвольного проекта:

```toml
[bundle]
script = "scripts/package.sh"
artifacts = [
    { name = "admin", kind = "executable" },
    { name = "assets", kind = "tar-gz" },
]
```

После сборки основного бинарника для каждой выбранной цели VerunaPack запускает
скрипт через Bash из корня Git-снимка. Он передаёт `VERUNA_RELEASE_VERSION`,
цель `<os>-<arch>` в `VERUNA_TARGET`, Rust triple в `VERUNA_RUST_TARGET`, путь к основному бинарнику
в `VERUNA_PRIMARY_BINARY` и пустой каталог `VERUNA_OUTPUT_DIR`. В `PATH` доступен
выбранный Rust toolchain, `CARGO_TARGET_DIR` указывает на его сборочный кэш.
Скрипт записывает файлы вида `<name>-<версия>-<os>-<arch>` в выходной каталог.
Для Windows executable получает суффикс `.exe`, для архива нужен суффикс `.tar.gz`.
Исполняемые файлы должны содержать версию выпуска и поддерживать `--version`.
CLI проверяет объявленные файлы, записывает роли, размеры и SHA-256 в `release.json`.
Подпись standalone относится к основному бинарнику. Его расширение на Linux
при необходимости задаётся через `rust.linux_extension` (без точки).

Другой файл: `veruna-pack --config path/settings.toml plan` — явно указанный
файл должен существовать. Пути внутри TOML отсчитываются от корня Git,
а `tauri.release_config` — от каталога приложения. Настройки для сборки должны
быть закоммичены вместе с исходниками.

Профиль сохраняет `identifier` и `plugins.updater.pubkey` из
`app/src-tauri/tauri.conf.json`. Закрытый ключ: `TAURI_SIGNING_PRIVATE_KEY` либо
`~/.tauri/<slug>.key`; пароль: `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
`src-tauri/tauri.release.conf.json` подключается автоматически, если существует;
без него достаточно основной конфигурации. Tauri использует свои платформенные
`tauri.macos.conf.json`/`tauri.linux.conf.json`, включая ASCII-имя исполняемого
файла macOS и настройки Debian «Моего Хоста». Frontend собирается один раз;
Tauri получает override с версией, включёнными bundle/updater artifacts и
пустым beforeBuildCommand. Версия передаётся также через VITE_APP_VERSION.
Изменения, которые сама Tauri вносит в Cargo-файлы, остаются во временном snapshot.
Манифесты, lock-файлы и исходники рабочего дерева продукта не переписываются.

## Публикация в Релизы

После сборки запустите мастер в каталоге продукта на коммите сборки.

```sh
veruna-pack publish
```

Мастер работает в терминале вне CI. В монорепозитории выберите приложение
или передайте `--config`. Команда находит каталоги в `releases/` с учётом
группы и префикса, показывает последние опубликованные версии и объясняет,
какие сборки пропущены. Фильтр `--platform windows` оставит отдельные сборки Windows.
Чтобы сразу выбрать каталог, выполните `veruna-pack publish "$dir" --wizard`.

Если готовы локальные сборки macOS и Windows одного номера и коммита,
выберите в мастере **macOS и Windows одним выпуском** или запустите
`veruna-pack publish --together`. Состав можно заранее проверить без сети
командой `veruna-pack publish --together --dry-run --json`.
Для сверки с сервером без отправки используйте `--check-remote`, а для
проверки уже опубликованной пары — `--check-only`.

1. Проверьте адрес приложения и выберите один комплект. Мастер читает публичный
   манифест v2 и страницы истории без токена. Приложение должно быть активным
   и публичным. Для первого выпуска нужна пустая история с HTTP 200.
   При 404 проверьте настройки приложения в Релизах.
2. VerunaPack проверит приватную копию выбранного каталога по плану Git,
   ключу приложения, подписям и контрольным суммам. Сверьте версию, платформы,
   перечень файлов и текст из `CHANGELOG.md`. Мастер не собирает приложение
   и не меняет номер внутри подписанного комплекта.
3. Подтвердите публикацию и введите показанную строку. По умолчанию выбран отказ.
   Создайте токен в Релизах в настройках приложения в разделе «Публикация из CLI».
   Мастер возьмёт его из `RELEASES_TOKEN` или запросит со скрытым вводом.
   Для полного production-выпуска Фывы задайте токен заранее через окружение
   и выполните [требования издателя](#стабильный-выпуск-фывы).
4. Перед отправкой мастер повторно сверит состояние сервера. Один
   `POST /api/v1/publish/{slug}` создаёт версию со всеми файлами.
   После успешного ответа VerunaPack выводит квитанцию и проверяет публичную
   выдачу, включая скачивание файлов и побайтовое сравнение.

**Версия уникальна для приложения.** Если macOS уже занимает `1.2.3`,
добавить Windows к ней через этот API нельзя. Для общего выпуска выберите
обе платформы сразу. После отправки одной ОС для следующей потребуется новый номер.
Свободная версия должна быть выше текущей для каждой выбранной платформы.
Например, при macOS `1.4.0` и Windows `1.2.0` можно отправить Windows `1.2.1`.
Предварительные версии не участвуют в выборе последней стабильной.
Версии с разными суффиксами `+build` и одинаковым приоритетом SemVer занимают один номер.

### Адрес и состав выпуска

| Профиль | Как определяется адрес | Что получает API |
| --- | --- | --- |
| standalone | `updates.manifest_url` или `updates.descriptor_url` в файле идентичности | Для каждого основного бинарника одна запись `executable` и часть `standalone_signature` с JWS. Дополнительные файлы из `bundle` передаются со своими ролями |
| Tauri | `plugins.releases.manifestUrl` или первый адрес Релизов в `plugins.updater.endpoints` | `installer` и `updater`, подпись `.sig` только у updater. Windows EXE отправляется один раз для двух ролей. macOS Universal получает цель `darwin-universal` |
| native-desktop | `origin` из `release/updates.toml` и `slug` из профиля | На каждую платформу один установщик и два архива, Full NUPKG и подписанное описание JSON |

Для standalone и Tauri можно заранее указать `manifest_url` в корне
`release.toml` или передать `--manifest-url https://app.releases.veruna.systems/my-app/manifest.json`.
При отсутствии адреса мастер предложит ввести его. Публичный slug берётся
из URL и может отличаться от имени локального пакета. Если адреса расходятся,
команда остановится. Для native-desktop подмена адреса запрещена.

Закрытый ключ, `release.json` и `SHA256SUMS` остаются локально. API получает
размер и SHA-256 каждого артефакта. Повтор сочетания цели, роли и формата
в одном выпуске запрещён. См. [контракт публикации из CLI](https://github.com/averichev/releases/blob/main/docs/cli-publication.md).

### Проверки без публикации

| Команда | Результат |
| --- | --- |
| `veruna-pack publish --dry-run` | Список локальных комплектов без сети. Содержимое и подписи проверяются после выбора |
| `veruna-pack publish --check-remote` | Сверка списка с опубликованными версиями |
| `veruna-pack publish "$dir"` | Локальная проверка и предпросмотр запроса без сети |
| `veruna-pack publish "$dir" --check-remote` | Проверка состояния конкретной версии и сверка файлов, если выпуск уже опубликован |
| `veruna-pack publish "$dir" --check-only` | Проверка опубликованной версии и её файлов |

Для машинного вывода добавьте `--json`. Команда `publish --json` без каталога
показывает локальный список. При потере ответа POST сначала выполните
`publish "$dir" --check-remote`. Если версия уже есть, повторная отправка
не требуется. Если квитанция получена, а проверка чтения прервалась, используйте
`--check-only`. Для адреса, введённого вручную, передайте тот же `--manifest-url`.

## Тестовый профиль native-desktop для Фывы

**По умолчанию сборки остаются локальными.** Фыва уже подключает SDK и обрабатывает
[события Velopack](https://docs.velopack.io/integrating/hooks) до запуска GUI.
Без `release/updates.toml` сетевые команды скрыты. План и `release.json` сохраняют
`"test_only": true` и для локального режима, и для изолированного стенда.
Все команды сборки ниже выполняются в изолированных копиях. Теги остаются в них.

Профиль подключается явно через [release.toml для Фывы](examples/fyva.release.toml).
Корневой `Cargo.toml` даёт базовую версию пакета `layout-detector`. Дальше
действуют обычные правила тегов и Conventional Commits. Каждая часть итогового
`X.Y.Z` должна быть в диапазоне 0–65535. Задайте одну или обе цели и
соответствующие секции `[native.macos]` и `[native.windows]`. У целей разные каналы.
Сценарий Mac задаётся относительно `app`, путь к публичной идентичности относительно
корня Git. Секции `[frontend]`, `[rust]`, `[bundle]` и `[tauri]` несовместимы с
этим профилем. Linux пока не поддерживается.

### Значок установщика Windows

С версии 0.12.0 приложение с профилем `native-desktop` может задать собственный
значок для Setup.exe и Update.exe. Добавьте параметр `icon` в существующую секцию.

```toml
[native.windows]
main_exe = "editor.exe"
channel = "win-x64"
icon = "assets/editor.ico"
```

Путь к файлу ICO задаётся относительно `app`. Файл должен входить в снимок Git.
VerunaPack передаёт его в Velopack через `--icon` только при упаковке Windows
и проверяет совпадение `setup.ico` в полном пакете с исходным файлом.
При отсутствии параметра сохраняется стандартное поведение Velopack.
Для значка программы и её ярлыков само приложение встраивает ресурс `ICON` в
главный EXE при компиляции. Состав входного каталога `--windows-stage` не меняется.

### Подготовка Mac и тестовой идентичности

Для этих команд нужны Git, Bash, Python 3, OpenSSL с Ed25519, Rust и Xcode Command
Line Tools. Для упаковки нужен .NET SDK и отдельно установленный
[vpk 1.2.161](https://www.nuget.org/packages/vpk/1.2.161).
Node, Docker и Tauri этому профилю не нужны. Начните в каталоге VerunaPack.
Укажите путь к существующему репозиторию Фывы в `fyva`.

```bash
set -euo pipefail
pack_root="$PWD"
fyva="$HOME/Documents/Проекты/Фыва"
cargo build --locked
bin=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"] + "/debug")')
export PATH="$bin:$HOME/.local/bin:$PATH"

# Разовая установка инструментов для сборки
rustup target add aarch64-apple-darwin x86_64-apple-darwin
dotnet tool install --tool-path "$HOME/.local/bin" vpk --version 1.2.161
vpk --help --skip-updates

work="$(mktemp -d)/Fyva exchange"
"$pack_root/examples/prepare-fyva-test.sh" "$fyva" "$work" 53770b6c21021429b266a3de8efcd076bafe4862
cd "$work/Fyva test"
CARGO_NET_GIT_FETCH_WITH_CLI=true cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
```

Для первого получения закреплённой библиотеки нужен доступ по SSH к
`averichev/veruna-desktop-updates`. С заполненным кэшем можно работать с
`CARGO_NET_OFFLINE=true`. Если на Apple silicon .NET из Homebrew виден только самому `dotnet`, задайте
`export DOTNET_ROOT_ARM64="$(brew --prefix dotnet)/libexec"` перед вызовом `vpk`.
VerunaPack читает версию из заголовка `vpk --help --skip-updates` и сам инструменты
не устанавливает. Упаковка запускается с `--skip-updates --delta None --noPortable`
в пустом каталоге для каждой цели. Штатные проверки SDK сохраняются.

[Скрипт подготовки](examples/prepare-fyva-test.sh) принимает новый абсолютный путь
вне исходников. Он делает `git archive` указанного коммита, создаёт отдельный Git-репозиторий
и копирует `examples/fyva.release.toml` в его корень под именем `release.toml`.
Для каждого запуска `openssl genpkey -algorithm Ed25519` создаёт тестовый ключ
`$work/test.pem` снаружи копии. Скрипт извлекает из публичного DER 32 байта
Ed25519, кодирует их в base64url без дополнения и создаёт `release/identity.json`.
Формат файла показан на открытых данных [тестового вектора](tests/fixtures/native-update.json).

```json
{
  "product_id": "b54ca4c7-e588-4844-b7bb-6ae05e59634d",
  "updates": {
    "public_key": {
      "kty": "OKP",
      "crv": "Ed25519",
      "x": "6kpsY-KcUgq-9VB7Ey7F-ZVHdq6-vnuSQh7qaRRG0iw"
    }
  }
}
```

Скрипт подставляет новый UUID в канонической записи и свой открытый ключ.
Он выполняет `git add -- release.toml release/identity.json` и создаёт
`fix: Добавлены настройки тестовой сборки`. Оба файла участвуют в отпечатке и
проверке снимка Git. Именно этот новый SHA попадёт в план и `fyva.bundle`.
Храните тестовый ключ отдельно от исходников и не используйте ключи других продуктов.
Для зашифрованного PKCS#8 пароль читается из `FYVA_KEY_PASSPHRASE`.

### План и macOS Universal

```bash
set -euo pipefail
: "${work:?Задайте путь к каталогу обмена}"
cd "$work/Fyva test"
unset FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
veruna-pack plan --platform all --json > "$work/plan.json"
release_dir=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["release_dir"] or sys.exit(1))' < "$work/plan.json")
cat "$work/plan.json"

veruna-pack plan --platform macos --json > "$work/mac.json"
mac_dir=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["release_dir"] or sys.exit(1))' < "$work/mac.json")
FYVA_SIGNING_KEY="$work/test.pem" veruna-pack build --platform macos
veruna-pack verify "$mac_dir" --platform macos
```

План работает без SDK, `vpk`, приватного ключа и Windows-входа. При отсутствии
релизного изменения поля `version` и `release_dir` равны `null`, список файлов пуст.
При сборке [скрипт Фывы](https://github.com/averichev/fyva/blob/53770b6c21021429b266a3de8efcd076bafe4862/run.sh)
из снимка `source_commit` получает только `--stage`, версию плана в
`VERUNA_RELEASE_VERSION`, `VERUNA_TARGET=macos-universal`, абсолютный пустой
`VERUNA_OUTPUT_DIR` и отдельный `CARGO_TARGET_DIR` в кэше VerunaPack.
До упаковки проверяются plist, два среза Mach-O, подпись и вывод `--version`
с таймаутом 10 секунд. GUI не запускается.

В [macOS pack](https://docs.velopack.io/reference/cli/content/vpk-osx)
`--packDir` указывает на сам `Fyva.app`. После добавления `UpdateMac` и `sq.version`
упаковщик [повторно подписывает приложение](https://github.com/velopack/velopack/blob/1.2.161/src/vpk/Velopack.Packaging.Unix/Commands/OsxPackCommandRunner.cs)
тем же сертификатом, что использовался при сборке `.app`. VerunaPack сравнивает
сертификаты arm64 и x86_64 и передаёт отпечаток в `--signAppIdentity`. Закрытый
ключ должен быть доступен `codesign` в связке ключей сборщика. Только для входной
подписи ad hoc используется `--signAppIdentity -`. При разных сертификатах,
ошибке чтения подписи или смене сертификата внутри `.nupkg` выпуск останавливается.

Проверка распаковывает `.pkg` через `pkgutil --expand-full`, сверяет исполняемый
файл и ресурсы подписи с `.nupkg` и запускает `codesign --verify --strict`
для обеих архитектур. Исходный Info.plist сохраняется целиком, включая
`local.fyva.Fyva` и `LSUIElement`. Подпись приложения внутри пакетов независима
от подписи метаданных издателем. По умолчанию `.pkg` не подписан сертификатом
Developer ID Installer и не заверен Apple. Настройки подписи и отдельная
проверка доверия ОС описаны в [сценарии двух версий](docs/fyva-updates-05.md).

### Передача в Windows и обратно

Передайте в доверенную Windows-среду только `$work/plan.json`, `$work/fyva.bundle`
и [fyva-windows-stage.ps1](examples/fyva-windows-stage.ps1) из VerunaPack.
Закрытый ключ остаётся на Mac. На Windows x64 нужны Git, PowerShell,
Visual Studio Build Tools с Desktop development with C++, Windows SDK и
Rust MSVC x64. Используйте новый каталог клона и новый выходной каталог.
Команды PowerShell предполагают, что три входных файла уже лежат в `$work`.

```powershell
$ErrorActionPreference = 'Stop'
$work = 'C:\Fyva exchange'
rustup target add x86_64-pc-windows-msvc
git clone --branch main "$work\fyva.bundle" "$work\Fyva test"
if ($LASTEXITCODE -ne 0) { throw 'git clone failed' }
Set-Location -LiteralPath "$work\Fyva test"
$env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'
cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
if ($LASTEXITCODE) { throw 'cargo fetch failed' }
powershell.exe -NoProfile -File "$work\fyva-windows-stage.ps1" -Plan "$work\plan.json" -Output "$work\windows stage"
if ($LASTEXITCODE -ne 0) { throw 'Windows stage failed' }
```

Скрипт проверяет план, чистоту копии и совпадение HEAD. Затем вызывает
`.\start-windows.cmd --stage` с той же версией, `VERUNA_TARGET=windows-x86_64`
и пустым `VERUNA_OUTPUT_DIR` в `payload`. [Build.ps1](https://github.com/averichev/fyva/blob/53770b6c21021429b266a3de8efcd076bafe4862/desktop/windows/Build.ps1)
проверяет PE, ресурсы версии и вывод `--version` на Windows.
Верните в `$work/windows stage` на Mac ровно два файла, сохранив структуру
`stage.json` и `payload/fyva.exe`. Сопроводительный JSON содержит
`source_commit`, `version`, `target`, `file_name`, `size_bytes` и `sha256`.
Он выявляет перепутанные сборки и повреждение при передаче. Доверие к источнику
обеспечивают Windows-среда и способ передачи.

```bash
set -euo pipefail
: "${work:?Задайте путь к каталогу обмена}"
cd "$work/Fyva test"
release_dir=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["release_dir"] or sys.exit(1))' < "$work/plan.json")
FYVA_SIGNING_KEY="$work/test.pem" veruna-pack build --platform all --windows-stage "$work/windows stage"
veruna-pack verify "$release_dir" --platform all
ls -1 "$release_dir"
```

Для отдельного комплекта Windows замените `all` на `windows` в плане, сборке
и проверке. Для новой общей сборки отсутствие или ошибка Windows-входа
прерывает всю операцию до запуска скрипта Mac. VerunaPack сверяет размер и хеш
временной копии, проверяет PE x64 GUI, строки FileVersion и ProductVersion,
числовые версии `X,Y,Z,0` и передаёт каталог этой копии в
[`vpk [win] pack`](https://docs.velopack.io/packaging/cross-compiling)
с [`--runtime win-x64`](https://docs.velopack.io/reference/cli/content/vpk-windows).
На Mac файлы CMD, EXE и установщики не запускаются. Проверяется вложенный в Setup
полный пакет. Повторный `build` готового выпуска и `verify` обходятся без
`vpk`, приватного ключа, папки Windows и сети. Для проверки Mac нужны штатные
`pkgutil` и `codesign`.

### Файлы и контракт Releases

Для версии `0.2.1` [правила имён Velopack](https://github.com/velopack/velopack/blob/1.2.161/src/vpk/Velopack.Core/DefaultName.cs)
и профиль дают следующие файлы.

| Target Releases | Роль и формат | Имя |
| --- | --- | --- |
| `darwin-universal` | `installer/pkg` | `Fyva-osx-universal-Setup.pkg` |
| `darwin-universal` | `archive/nupkg` | `Fyva-0.2.1-osx-universal-full.nupkg` |
| `darwin-universal` | `archive/json` | `fyva-0.2.1-macos-universal-update.json` |
| `windows-x86_64` | `installer/exe` | `Fyva-win-x64-Setup.exe` |
| `windows-x86_64` | `archive/nupkg` | `Fyva-0.2.1-win-x64-full.nupkg` |
| `windows-x86_64` | `archive/json` | `fyva-0.2.1-windows-x86_64-update.json` |

В каждом каталоге также есть `CHANGELOG.md`, `release.json` и `SHA256SUMS`.
Итого шесть файлов в `releases/0.2.1-macos-universal` или
`releases/0.2.1-windows-x86_64`, девять в `releases/0.2.1`.
Временный `releases.<channel>.json` служит для сверки одного `Full` с байтами
пакета при упаковке. Локальный `release.json` описывает весь комплект.
Публичный `manifest.json` формирует Releases.

Каждый `*-update.json` содержит только поле `jws` с Compact JWS. Заголовок
содержит `alg=EdDSA`, `typ=veruna-native-update+jws` и `kid` по RFC 7638.
Проверяйте подпись Ed25519 по ключу из закреплённой идентичности приложения.
Подписаны `schema_version=1`, `product_id`, `slug`, `pack_id`, `version`,
`source_commit`, `target`, `channel`, объекты `package` и `installer`.
В каждом объекте есть `file_name`, `size_bytes` и `sha256` в нижнем регистре
по окончательным байтам. [Эталон для клиента](tests/fixtures/native-update.json)
содержит тестовый JWK, заголовок, ожидаемое содержимое и подписанный JSON.
Хеши в этом примере соответствуют строкам `test package` и `test installer` без перевода строки.

При [публикации](https://github.com/averichev/releases/blob/c2928c21b0b09547a5c19579a378cb6af49903b7/src/http/api_publish.rs)
все файлы выбранного комплекта передаются одним запросом без роли `updater` и полей `signature`
и `standalone_signature`. В [публичном манифесте](https://github.com/averichev/releases/blob/c2928c21b0b09547a5c19579a378cb6af49903b7/src/services/manifest.rs)
архивы не получают `signed_metadata`. Клиент находит пару JSON и nupkg
одной версии в `latest_by_type.archive[target]`, проверяет подпись, продукт,
платформу, канал, размер и хеш пакета. Имя для Velopack берётся из подписанного
`package.file_name`.

### Публикация на стенд

В [сценарии A → B](docs/fyva-updates-05.md) приведены команды для чистого
Releases, сборки, проверки сайта и обеих ОС. Приёмку завершает запуск новой
версии из места установки с новым PID и сохранёнными настройками.

В одноразовой копии **до сборки** добавьте в существующую секцию `[native]`
строку `delivery = "staging"`. В `release/updates.toml` укажите единственную строку
`origin = "https://<имя-вашего-стенда>"`. Зафиксируйте оба файла и идентичность
в Git. Адрес входит в отпечаток, план и `release.json`. Для этого режима CLI пишет
«Только для изолированного стенда». Старые выпуски остаются локальными.
Отдельно задайте в доверенном окружении оператора `VERUNA_STAGING_ORIGIN`
по известному адресу стенда. Проверяется совпадение HTTPS, имени и порта.
Запрещены логин, пароль, путь кроме корня, запрос, фрагмент, демонстрационный
и публичный адреса. Клиент публикации не следует перенаправлениям.

В чистой копии на исходном коммите с соответствующими тегами задайте `dir`
из `release_dir` плана двух платформ. Путь может быть абсолютным.

```bash
veruna-pack verify "$dir" --platform all
veruna-pack publish "$dir" --dry-run --json
# Только на стенде, с RELEASES_TOKEN приложения в окружении этой команды
veruna-pack publish "$dir" --staging --json
# Повторить только публичные GET без токена
veruna-pack publish "$dir" --check-only
```

Без флагов `publish "$dir"` показывает предварительный просмотр. Режимы
взаимоисключающие и принимают `--config`. Для стенда профиль должен совпадать
со встроенным `release.toml`. После полной проверки приватной копии девяти
файлов предпросмотр показывает `release`, имена частей и файлов, `origin`,
`version`, `can_publish` и `reason`. Сеть, токен и закрытый ключ ему не нужны.
У локального выпуска или при отсутствии доверенного адреса `can_publish=false`.
Неполный комплект, другой коммит и повреждённые подписи приводят к ошибке.

Для отправки на стенд укажите `--staging` с каталогом или подтвердите выпуск в мастере. Один POST передаёт JSON с текстом
проверенного `CHANGELOG.md` в `notes` и шесть файлов. Квитанция выводится в stdout.
Сохраняйте её вне каталога выпуска. `201` означает создание, `200` — точный
повтор с теми же ID и временем. При потере ответа повторите ту же команду с
теми же байтами и описанием без пересборки. При `409` остановитесь.
После принятого POST CLI сверяет время квитанции с `published_at` установщиков
и архивов обеих платформ, проверяет манифест и историю, сравнивает байты шести файлов.
Повтор роли или цели в манифесте прерывает проверку. При ошибке чтения сохраните
квитанцию и повторите `--check-only`. Этот режим сравнивает время во всех
четырёх записях и скачивает файлы без токена.

Для [изолированной проверки на Mac](docs/fyva-updates-05.md#автоматический-опыт-на-loopback)
используйте `scripts/fyva-releases.py smoke` с двумя комплектами для loopback.
Сценарий проверяет запросы настоящего SDK для обеих платформ, обрыв
скачивания, чужую подпись, подмену кэша и отказ запуска обновлятора.
С `--chrome "$chrome" --browser-downloads` Chromium нажимает обе кнопки
сайта и сверяет скачанные установщики. Запускать их следует только на
отдельных чистых машинах с доверенным HTTPS-стендом.

### Воспроизводимая проверка с настоящим vpk

Из каталога VerunaPack с настроенными выше `PATH` и `fyva` выполните команды
отдельно от обычного `cargo test --locked`.

```bash
cd "$pack_root"
cargo test --locked --test native -- --ignored
./scripts/check-fyva-velopack.sh "$fyva" 53770b6c21021429b266a3de8efcd076bafe4862
```

Первый прогон использует настоящий `vpk` для небольшого приложения Mac и
синтетического PE с ресурсом версии. Второй собирает настоящую Фыву для Mac,
показывает план и файлы, удаляет временный приватный ключ и повторяет проверку
и `build`. Для проверки с настоящим MSVC-бинарником пройдите шаги обмена выше.
Результаты и пример плана приведены в [отчёте приёмки](docs/acceptance.md#native-desktop-и-velopack-для-фывы).
В обычных тестах на Mac используется заменитель `vpk`, временный Git, отдельная
пара Ed25519, Python 3 и системные `clang`, `codesign`, `pkgbuild`, `productbuild`, `pkgutil`.

По умолчанию тестовое приложение получает подпись ad hoc. Чтобы проверить
сохранение постоянной подписи и отказ при её подмене на ad hoc, задайте
`VERUNA_TEST_MACOS_IDENTITY` с 40-значным отпечатком тестового сертификата
и запустите `cargo test --locked --test native -- --include-ignored`.

## Локальные сборки macOS и Windows из production-профиля

В каталоге Фывы запустите `veruna-pack build` и выберите **macOS**, **Windows**
или **Все платформы**. Локальная сборка автоматически берёт последний коммит
текущей ветки. Незакоммиченные правки, включая добавленные в индекс, остаются
в рабочей копии и не попадают в комплект.

Чтобы собрать обе платформы без меню, выполните

```sh
veruna-pack build --platform all
```

Без `--windows-stage` и настроек распространения команда собирает на Mac два
локальных комплекта из одного коммита. С версии 0.10.0 у них общие номер
и список изменений. У каждой платформы свой каталог в `releases/`.
Каждый комплект проверяется и сохраняется отдельно. Если вторая сборка прервалась,
повторите команду. Проверенный первый комплект останется на месте.

Чтобы посмотреть локальные планы, выполните `veruna-pack plan --platform macos` и
`veruna-pack plan --platform windows` по отдельности. `veruna-pack plan --platform all`
готовит план выпуска с тегом для издателя. Все три плана выбирают один номер.

Для одной платформы выберите её в меню или передайте имя в `--platform`.
Пример для Windows

```sh
veruna-pack plan --platform windows --json
veruna-pack build --platform windows
veruna-pack verify "releases/<версия>-windows-x86_64" --platform windows
```

Для кросс-сборки установите Rust с целью `x86_64-pc-windows-msvc`, LLVM,
`lld-link` и `cargo-xwin`. Заранее подготовьте кэш Windows SDK и CRT x64.
Без `--windows-stage` VerunaPack запускает `native.macos.stage_script` из снимка
Git с `--stage` и `VERUNA_TARGET=windows-x86_64`. Скрипт должен выдать только
`fyva.exe`. Проверяются архитектура, ресурсы версии и полный пакет внутри Setup.
В этом режиме установщик не подписан Authenticode. Запуск EXE проверяйте на Windows.

Явный `--windows-stage` всегда имеет приоритет. Если заданы `VERUNA_WINDOWS_SIGNER`
или `VERUNA_PRODUCTION_CONFIG`, нужны настройки издателя, адаптер подписи и
проверенный подписанный вход Windows. Для общего выпуска с тегом используйте
`veruna-pack build --platform all --windows-stage "<каталог>"`
с [настройками издателя](docs/fyva-production.md).

Для macOS выполните

```sh
veruna-pack plan --platform macos --json
veruna-pack build --platform macos
veruna-pack verify "releases/<версия>-macos-universal" --platform macos
```

Сохраняется подпись приложения Mac из `--stage`. По умолчанию PKG собирается
без Developer ID Installer и нотариализации. Система может отклонить установку.
Если заданы `VERUNA_PRODUCTION_CONFIG`, `VERUNA_MACOS_INSTALLER_IDENTITY` или
`VERUNA_MACOS_NOTARY_PROFILE`, обязательны все настройки подписи Mac и проверки
Apple. Ошибка подписи останавливает сборку macOS.

Для обеих платформ нужны [зависимости runtime и vpk](docs/fyva-production.md).
Версию и каталог берите из плана. В отдельном комплекте шесть файлов.
Приложение использует постоянные UUID, ключ и адрес Releases.
Подпись Ed25519 описания обновления обязательна.

В плане и `release.json` отдельного комплекта указаны `delivery = production`,
`publication_blocked = true` и `tag = null`. Команда не занимает тег общего
выпуска. Повторный запуск проверяет уже сохранённые файлы. Флаг `publication_blocked` закрывает автоматическую
отправку через `--production` и `--staging`.
[Мастер публикации](#публикация-в-релизы) позволяет явно подтвердить одну
платформу или обе сразу. При выборе двух ОС мастер проверяет каждый комплект
по общему плану и отправляет все шесть файлов за один запрос. Разные коммиты,
номера, профили или описания изменений останавливают проверку. Для каждой
платформы обязательна JWS. Мастер не требует отчётов
Developer ID, нотариализации, Authenticode и приёмки стенда. Пользователи могут
столкнуться с предупреждениями ОС при установке. Для выпуска с тегом соберите обе платформы с
[настройками издателя](docs/fyva-production.md).

При расчёте номера VerunaPack учитывает локальные сборки обеих ОС в `releases/`.
Он выбирает старшую версию из истории текущего коммита после последнего релизного
тега, сверяет подписи, исходный коммит и хеши файлов. В расчёт номера и локальный
`CHANGELOG.md` попадают изменения после этой сборки. Её версию и коммит можно
посмотреть в `previous_build` плана одной ОС и `release.json`. Например, если
macOS дошла до `0.5.0`, а Windows до `0.4.0`, следующий `fix` даст обеим ОС
`0.5.1`. При сборке второй ОС на том же коммите номер сохраняется.

Оставьте последний комплект каждой платформы на месте. Если подходящих локальных
сборок нет, расчёт начинается от тега или версии в `Cargo.toml`.
У выпуска с тегом список изменений охватывает весь диапазон от предыдущего
тега. После создания тега проверка этого выпуска работает в чистой копии Git.

Файлы `release.toml`, `Cargo.toml`, `release/identity.json` и `release/updates.toml`
должны совпадать со снимком Git. Смена HEAD во время сборки останавливает
сохранение комплекта.

## Стабильный выпуск Фывы

`native.delivery = "production"` задаётся до сборки в профиле Фывы. Нужны
публичная идентичность владельца, две платформы из одного Git-коммита и
независимая [конфигурация издателя](examples/fyva.production.toml.example).
Установите `VERUNA_PRODUCTION_CONFIG` в абсолютный путь к ней вне Git.
Ключ Ed25519 используется при сборке, токен приложения только при отправке.
Стенд и production используют разные сессии, ключи и токены.

```bash
veruna-pack plan --platform all --json
# После сборки обеих платформ и проверки подписей
veruna-pack verify "$dir" --platform all
veruna-pack publish "$dir" --dry-run --json
veruna-pack publish "$dir" --check-remote --json
```

Предпросмотр вычисляет `digest` как SHA-256 исходных байтов `SHA256SUMS`.
Проверка сервера читает манифест, историю и файлы без авторизации.
Она сохраняет исходное состояние рядом с настройками издателя. Только
отдельное подтверждение версии и digest разрешает `--production`.
При обнаружении уже опубликованной версии команда сверяет файлы без POST.
В [инструкции](docs/fyva-production.md) описаны допуск обеих установок,
сохранение выпуска с тегом, отдельный запуск, проверка сайта и восстановление.

## Правила версии и changelog

Основа — наибольший по SemVer стабильный достижимый тег `vX.Y.Z`.
Теги с pre-release или build metadata пропускаются.
Диапазон — `<предыдущий-тег>..<исходный-SHA>`; без тегов — вся история,
а база берётся из манифеста приложения. Если HEAD уже имеет релизный тег,
используется его версия и диапазон от предыдущего релиза.

| Изменения в диапазоне | Повышение |
| --- | --- |
| `fix`, `perf`, `deps`, `revert` | patch |
| `feat` | minor |
| Conventional-заголовок с `!` или footer `BREAKING CHANGE:` / `BREAKING-CHANGE:` | minor до 1.0, major начиная с 1.0 |
| Только технические коммиты без breaking change | Нового выпуска нет |

Для всего диапазона выбирается максимальный шаг повышения.
Например, три `fix` после `v0.9.0` вместе дают `0.9.1`. Если успешно выполнить
`build` сразу после первого `fix`, он получит тег `v0.9.1`, а следующая сборка
с новым `fix` получит `v0.9.2`. Коммиты, меняющие только `exclude`, не учитываются.
Смешанный коммит учитывается целиком. Имя каталога сравнивается по компонентам пути.
Обычные merge-сообщения и технические записи пропускаются; каждый Git-коммит
попадает в одну группу. Breaking change имеет отдельную группу с пояснением
из footer. Scope и исходный текст сохраняются.

С версии 0.7.0, если рассчитанный тег уже занят, CLI повторяет тот же шаг
(`patch`, `minor` или `major`) до первого свободного номера. Например, после
`git commit --amend` тег `v0.19.0` может остаться на прежнем коммите. Если
последний достижимый тег — `v0.18.0` и с тех пор добавлен `feat`, команды
`plan` и `build` выберут `v0.20.0`. В changelog войдут изменения из диапазона
`v0.18.0..HEAD`.

План, CHANGELOG.md и текст аннотации тега используют одну строку Markdown,
включая заголовок и завершающий перевод строки. Локальный тег всегда указывает
на собранный SHA. Если другой коммит занял выбранный тег уже во время сборки,
CLI сохраняет этот тег и останавливается. Повторный `build` пересчитает версию.
Для одного профиля у заранее назначенного тега на том же SHA аннотация приводится к changelog
после успешной проверки. Совпадающий тег не изменяется при повторе.
Старые конфигурации с `push_tag = true` поддерживаются. CLI сообщает, что тег сохранён локально.

Для shallow/partial clone, известных пропусков объектов и `--no-tags` выводится
инструкция получить историю. В расчёте участвуют теги, доступные в данной
копии репозитория.

## Ключи и совместимость обновлений

CLI использует существующие ключи продукта и не генерирует замену.
Переменная `private_key_env` имеет приоритет над `private_key_file` и может
содержать сам ключ или путь. Поддерживается `~` в локальных путях.
Пароль явно заданного ключа берётся из `password_env`. Без него используется
пустая строка. Ключи не записываются в комплект выпуска.

На Mac для `native-desktop` с `delivery = "production"` можно один раз
привязать зашифрованный PKCS#8 и пароль из связки ключей к рабочей копии.
При отсутствии переменных ключа, пароля и `signing.private_key_file` сборщик
читает `~/.config/veruna-pack/signing/<config_sha256>.toml`. Возьмите
`config_sha256` из проверенного плана. Пример файла на машине издателя

```toml
repository = "/полный/путь/к/репозиторию"
private_key_file = "~/.config/fyva/release/fyva.pem"
service = "systems.veruna.fyva.release-signing"
account = "fyva-production"
```

Файл и ключ храните вне Git с правами `600`, без симлинков. Запись пароля
в связке ключей должна содержать указанные service и account. При изменении
профиля, идентичности или адреса сверьте их перед настройкой нового отпечатка.
План, проверка и повтор готовой сборки не запрашивают пароль.

Для standalone CLI ищет `release.config.json`, затем `update-identity.json`
рядом с Cargo.toml приложения. Через `signing.identity` можно указать файл явно.
Он содержит постоянный UUID в `product_id` и публичный OKP/Ed25519 JWK
в `updates.public_key` или, для файла без секции `updates`, в `public_key`.
PKCS#8 PEM может быть зашифрован.
Сохраняется JWS Compact/EdDSA: typ `releases-standalone+jws`, RFC 7638 kid,
schema_version 1, application_id, version, os, arch, size_bytes и sha256.
macOS называется `macos` в имени файла и `darwin` в протоколе обновления.

Tauri читает base64 minisign secret key; публичный ключ берётся только из
доверенной конфигурации приложения. Перед сборкой проверяется пара ключей.
Подписи `.sig` берутся у Tauri и криптографически проверяются по окончательным
байтам. При стандартном наборе платформ Tauri выпускает следующие файлы.

| Платформа | Установщик | Пакет обновления и его подпись |
| --- | --- | --- |
| Linux x86_64 | `.deb` с отдельной `.deb.sig` | `.AppImage` и `.AppImage.sig` |
| Windows x86_64 | NSIS `-setup.exe` | Тот же `-setup.exe` и `-setup.exe.sig` |
| macOS Universal | `.dmg` | `.app.tar.gz` и `.app.tar.gz.sig` |

В `release.json` у каждой платформы один пакет с ролью `updater`.
Linux AppImage подходит для обновления приложения, запущенного из AppImage.
Для установок через Debian в комплекте также есть подписанный DEB.
Выпуски VerunaPack 0.1.0 проверяются по прежнему составу с DEB в обеих ролях.
Universal объявляет оба update target: `darwin-aarch64`, `darwin-x86_64`.
Это подписи обновлений; macOS publisher signing/notarization и Windows
Authenticode настраиваются отдельно средствами Tauri.

Закрытые переменные удаляются из окружения frontend и сторонних проверок;
Tauri получает свой ключ только на этапе упаковки. В Docker используются
BuildKit secrets с временными файлами mode 0600. Значения не становятся
build arguments, ENV образа или полями release.json.

## Готовый выпуск и восстановление

Выпуск с тегом требует чистых исходников, включая untracked-файлы. Каталог `releases/`
зарезервирован для результата и не должен содержать отслеживаемых файлов.
Его собственные выходы и исключённый независимый продукт не мешают повтору.
Можно дополнительно добавить `/releases/` в .gitignore для обычных команд Git.
Git submodules пока не поддерживаются.

Сборка использует временный Git snapshot зафиксированного SHA. Изменение HEAD,
исходников или влияющих на план тегов останавливает публикацию. Для каждой
`release_group` действуют отдельная блокировка и кэш компиляции. У профилей
без группы в монорепозитории они разделены по `slug`. При одном профиле без группы
используется кэш репозитория. Блокировки действуют и между Git worktree,
включая сборки одного профиля для разных платформ, и освобождаются при выходе процесса.
Проверенные комплекты публикуются по очереди под общей блокировкой Git-тега.
Состав, версии пакетов, архитектуры, хеши и подписи
проверяются перед атомарным сохранением готового каталога. По умолчанию комплект для всех
настроенных платформ в репозитории с одним профилем сохраняется в `releases/<версия>`. При выборе одной из
нескольких платформ путь включает её ОС и архитектуру, например
`releases/1.2.3-windows-x86_64/`. Так для одного коммита можно по очереди
собрать несколько платформ. Все комплекты этого выпуска используют один тег.
Затем создаётся тег. Ошибка сборки/проверки не создаёт итоговый каталог и тег;
временный каталог сохраняется для диагностики, его путь выводится в ошибке.

В комплекте есть `CHANGELOG.md`, `release.json`, `SHA256SUMS`, дистрибутивы
выбранных платформ и все фактические updater/signature-файлы. release.json содержит
версии продукта/CLI, SHA, оба тега, идентичность, fingerprint конфигурации,
OS/архитектуру/protocol target, роли, имя, размер, SHA-256 и имя подписи.
SHA256SUMS покрывает все остальные файлы, включая changelog, metadata и подписи.

После успешного `build` CLI выводит путь к выпуску, тег, исходный коммит и
примечания к релизу из того же changelog. При повторном запуске на том же коммите
CLI также сообщает, что выпуск уже собран и проверен.
Если новый выпуск не требуется, `build` показывает текущий релизный тег и
путь к каталогу выпуска. Если каталог отсутствует в этой рабочей
копии или в истории ветки ещё нет релизных тегов, команда сообщает об этом.

Повторный `make release` проверяет готовый комплект публичным ключом, не требует
закрытого ключа и сборочных SDK. Если комплект готов, а тег ещё не создан,
CLI завершает тегирование. Конфликтующий или повреждённый выпуск сохраняется без перезаписи.
При конфликте CLI перечисляет отсутствующие и лишние файлы, показывает различия
полей `release.json` или ожидаемые и фактические размер/SHA-256 повреждённого
артефакта. Наличие `build.json` без `release.json` отдельно отмечается как
неполный комплект VerunaPack.

Для незавершённой локальной сборки ошибка предлагает команды: переместить каталог
в свободный соседний каталог `.conflict-<имя каталога выпуска>-<номер>` с `mv -n` и повторить `build`
с прежним `--config`, если он был указан. Это только подсказка: CLI сама ничего
не перемещает. Если выпуск уже опубликован, восстановите полный комплект из
доверенной копии и используйте исходный коммит и настройки этого выпуска;
новые изменения должны получить следующую версию.

Для отдельной проверки выполните `veruna-pack verify releases/<версия>` на исходном коммите.
Для одной платформы передайте каталог сборки, например
`veruna-pack verify releases/1.2.3-windows-x86_64`. Если каталог переименован,
укажите платформу явно через `--platform windows`.
Проверка DMG требует macOS. Она монтирует read-only образ и сравнивает приложение
с архивом updater. Для AppImage проверяются тип образа, архитектура ELF и версия
в desktop-файле внутри SquashFS. Для DEB и NSIS проверяются формат пакета,
версия и архитектура приложения.
Standalone запускает `version_args` нативного бинарника. У чужих бинарников
проверяется формат/архитектура и наличие версии; их runtime совместимость требует
отдельного запуска клиента на соответствующей ОС.

## Проверки

```sh
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

Сквозные тесты сборки сайта запускаются отдельно командой
`cargo test --locked --test site -- --include-ignored`. Для них нужны Node.js 22.19+,
npm и установленный Chrome или Chromium.

Команда `python3 scripts/check-publish.py` проверяет standalone и Tauri
на временном экземпляре Релизов на loopback. Укажите путь к исходникам
сервера через `--releases`, если они находятся вне `../Релизы`. Для проверки
отдельных сборок Фывы передайте через `--native` пути к подписанным каталогам.
Для проверки обеих ОС в одном выпуске укажите `--together ../Фыва`. Проверка создаёт
одноразовые базу и токен. Выпуски в основном сервисе не меняются.

Тесты транзакций используют временные Git-репозитории, настоящие ключи и bare
origin; сборочные файлы в них синтетические. Проверки продуктов и установки
обновления описаны отдельно в [отчёте приёмки](docs/acceptance.md).

Контракты сверены с [MockPort](https://github.com/averichev/mockport/blob/main/docs/releases.md),
[Моим Хостом](https://github.com/averichev/host-util/blob/main/apps/desktop/README.md#local-release-builds),
[Релизами](https://github.com/averichev/releases/blob/main/README.md#L138),
[standalone-updater](https://github.com/averichev/standalone-updater) и
[veruna-tauri-updates](https://github.com/averichev/veruna-tauri-updates).
