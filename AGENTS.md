# AGENTS.md — Полное руководство по проекту RustTube для AI-агентов

Этот документ содержит всю критическую архитектурную, аппаратную и историческую информацию о репозитории **Dizhuen/RustTube**, необходимую для безопасного и эффективного продолжения разработки без регрессий.

---

## 1. Суть и цель проекта

**RustTube** — нативный YouTube TV клиент, написанный на чистом Rust (**`std`-only, ноль внешних крейтов**) специально для старых телевизоров **LG webOS 3.5** (ARMv7, GPU Mali-450 GLES2, ограниченные CPU и ОЗУ).

- **Главная цель:** 1:1 визуальный и функциональный паритет с официальным **YouTube for TV** (Cobalt / Android TV UI) на русском языке, с аппаратным декодированием видео через **webOS Starfish Media APIs**, плавным интерфейсом на слабом Mali-450 и полной кросс-девайсной синхронизацией аккаунта YouTube (ТВ ↔ телефон/ПК).
- **Язык интерфейса и общения:** русский.
- **Лицензия:** MIT.

---

## 2. Жёсткие инженерные ограничения (НИКОГДА не нарушать)

1. **Ноль внешних зависимостей (`std`-only):**
   - В `Cargo.toml` нет и не должно быть сторонних крейтов. HTTP/TLS-клиент, JSON-парсер, JPEG-декодер, SHA-256, QR-генератор, парсеры MP4/HLS, GLES2-рендерер, webOS FFI и локальный HTTP-сервер написаны вручную на `std` (за исключением встроенного C-движка QuickJS-NG для расшифровки `n`/signature-параметров).
2. **Совместимость с `rustc` < 1.70 (кросс-компилятор webOS):**
   - Целевой тулчейн в джобе `build-webos-ipk` использует старую версию `rustc`.
   - **ЗАПРЕЩЕНО** использовать `std::sync::OnceLock`, `let ... else`, `Option::is_some_and`, `usize::div_ceil` и другой синтаксис Rust ≥ 1.65/1.70.
   - Перед завершением любой задачи **обязательно** проверяй, что в CI зелёные **оба** джоба: `test` (включая `cargo clippy --workspace --all-targets`) и `build-webos-ipk`.
3. **Приватность и безопасность:**
   - **НИКОГДА** не коммить личные токены пользователя (LG DevMode `sessionToken`, OAuth-токены, refresh-токены, cookie) в публичный репозиторий. Все токены хранятся исключительно локально на телевизоре в `AppConfig`.
   - Не декомпилировать и не копировать исходный код проприетарного YouTube for TV. Ориентироваться только на публичный протокол InnerTube, открытые скриншоты UI и собственную кодовую базу.

---

## 3. Структура репозитория

Рабочее пространство состоит из **8 крейтов** (профиль `release`: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`):

### `crates/rusttube-core/src/` — Базовые модели, сеть, хранилище, утилиты
- `models.rs` — доменные структуры (`VideoItem` с `watched_progress: f32` и `channel_avatar_url`, `SubscribedChannel`, `FeedPage` с `subscribed_channels`, `PlaybackInfo` с `stream_user_agent`, `playback_url`, `watchtime_url`, `tracking_cpn`, `chapters`, `captions`, `related_videos`, структуры лент, полок, комментариев, глав, плейлистов).
- `http.rs` — собственный HTTP/HTTPS-клиент с keep-alive пулом на **8 соединений** и детектором зависания скорости (low-speed stall detection) для стабильной загрузки VOD и миниатюр; HTTP `428` на `oauth2.googleapis.com/token` (`authorization_pending`) логируется как `DEBUG`.
- `json.rs` — собственный легковесный JSON-парсер (`JsonValue`, `.path(&[...])`, `.yt_text()`).
- `jpeg.rs` — встроенный декодер JPEG для миниатюр и круглых аватаров каналов.
- `sha256.rs` — SHA-256 на `std`.
- `config.rs` — `AppConfig` (настройки качества, субтитров, SponsorBlock, анимаций, локальное хранение OAuth-токенов и ссылки LG DevMode).
- `storage.rs` — локальная история просмотров, позиции резюме (`resume_position`), `AsyncDiskWriter` (асинхронная запись на диск без блокировки UI-потока), локальные полки библиотеки.
- `cache.rs` — кеш миниатюр и метаданных.
- `i18n.rs` — русская локализация интерфейса.
- `error.rs` — единый тип ошибок `Error` / `Result`.

### `crates/rusttube-innertube/src/` — Клиент YouTube InnerTube API
- `lib.rs` — `InnerTubeClient`, все **11 профилей** клиентов (`TvHtml5`, `TvSamsung`, `TvDowngraded`, `Web`, `Android`, `VisionOs`, `AndroidVr`, `Ios`, `IosProducer`, `TvEmbedded`, `WebEmbedded`), OAuth TV Device Code Flow, автообновление истёкшего токена (`refresh_access_token_auto`), заголовок `X-Goog-Visitor-Id`, метод `execute_tv_authed_get` (авторизованный GET от имени `TVHTML5` с автообновлением токена при HTTP 401/403).
- `actions.rs` — загрузка лент (Главная, Подписки `FEsubscriptions`, История `FEhistory`, Библиотека, Shorts, Каналы, Поиск + `search_continuation`, Плейлисты и Джемы `RD...`, продолжения лент и полок), `generate_cpn`, `fetch_playback`, `report_playback_start`, `report_watchtime`, лайки/дизлайки, подписки, комментарии с пагинацией.
- `parser.rs` — парсинг ответов `/youtubei/v1/browse`, `/youtubei/v1/search`, `/youtubei/v1/next`, `/youtubei/v1/player`; извлечение `channel_avatar_url` из `tileRenderer`/`videoRenderer`/`gridVideoRenderer`/`lockupViewModel` и списка `subscribed_channels` из `FEsubscriptions`; парсинг глав из `macroMarkersListItemRenderer` / `chapterRenderer` и фоллбек-парсинг таймкодов (включая `[00:00]` в квадратных скобках) из `shortDescription`; извлечение `watched_progress` из `thumbnailOverlayResumePlaybackRenderer`.
- `decipher.rs` — расшифровка `signatureCipher` и `n`-параметра через встроенный **QuickJS-NG** + EJS-пайплайн (idle TTL **30 минут / 1800с**, дисковый кеш `<data_dir>/player_cache/{base.js,url.txt}`).

### `crates/rusttube-player/src/` — Плеер и медиапотоки
- `lib.rs` — абстракция плеера (`PlaybackState`, переключение паузы, перемотка, выбор аудио/видео-потоков, режим `audio_only`, адаптивный битрейт ABR, учёт аппаратного резюме).
- `mp4.rs` — работа с VOD MP4/fMP4-потоками.
- `hls.rs` — парсинг и воспроизведение HLS-манифестов для прямых эфиров.

### `crates/rusttube-sponsorblock/src/` и `crates/rusttube-subtitles/src/`
- `rusttube-sponsorblock/src/lib.rs` — загрузка сегментов SponsorBlock и автопропуск спонсорских вставок/интро/аутро.
- `rusttube-subtitles/src/lib.rs` — загрузка, парсинг и перевод субтитров на предпочитаемый язык.

### `crates/rusttube-ui/src/` — Интерфейс и рендеринг
- `lib.rs` — все экраны с 1:1 паритетом YouTube TV Cobalt 1080p:
  - Главная без чужеродного верхнего `SearchBar` (поиск живёт в сайдбаре), сетка карточек `432×243` (16:9), `CARD_GAP = 28`, `SHELF_STEP_Y = 408` (3.7+ карточки в ряд и 2 полные полки на экране), круглые аватары каналов (`r = 18px`, ключ `av:<cid>`), 2-строчные заголовки `24px` bold с `…`.
  - Подписки с верхней горизонтальной лентой до 16 подписанных каналов (`r = 40px` + подпись до 14 символов, фокус через `CategoryChips`, переход на `ActiveScreen::Channel`).
  - Поиск с TV-клавиатурой и сеткой результатов 3×2 (6 видимых карточек) с ленивой пагинацией.
  - Канал, Плейлист/Джем, Библиотека, Плеер/OSD, Выбор аккаунта, Настройки с вкладкой «Анимации», 340×340 QR-экран входа.
- `panels.rs` — боковые панели плеера: 6-вкладочная `PlayerPanel::Settings` с индикаторами `›`/`←`, `PlayerPanel::Chapters` (главы видео), описание, комментарии (5 строк для сфокусированного комментария, 3 для остальных, ленивая пагинация), Up Next, а также 1:1 оверлей `draw_shorts_overlay` (тонкая красная полоса прогресса `4px` под 9:16 плоскостью, аватар канала слева внизу, 5 круглых кнопок справа: Нравится / Не нравится / Комментарии / Субтитры / Канал).
- `software.rs` — программный 1080p-рендерер для генерации эталонных мокапов и автоматического визуального тестирования в CI.

### `crates/rusttube-webos/src/` — Платформенный слой LG webOS 3.5
- `lib.rs` — EGL/GLES2 контекст (нативный буфер 1280×720, VRAM-кеш текстур с лимитом **24 МБ**), double-buffered VBO ring, шейдеры (`solid_prog`, `SdfRect`, 9-slice `circle_tex`, `highp` UV шрифтов), единый детектор webOS SDL ABI `is_webos_key_event_abi` для `0x300`/`0x301`, обработка пульта LG (`EXIT` → `PlatformEvent::Quit`, мгновенный `OK`, `CH+`/`CH-`, цифровые клавиши, `Background`), определение среды `is_webos_runtime()`.
- `starfish.rs` — единственный аппаратный медиа-пайплайн **webOS Starfish Media APIs** (мёртвый `ndl.rs` полностью удалён), проброс точного `stream_user_agent`, аппаратное возобновление позиции.

### `crates/rusttube-app/src/` — Точка входа и модульная оркестрация
Монолит `main.rs` декомпозирован на 4 логических модуля:
- `main.rs` (~1260 строк) — точка входа, инициализация, главный цикл отрисовки/событий и таймеров watchtime.
- `state.rs` — `AsyncMsg`, `AppState`, `advance_queue`, `focused_video_card`, `merge_subscribed_channels`, `evaluate_watch_digit_action`, регрессионные unit-тесты.
- `async_events.rs` — диспетчер фоновых сообщений `process_async_msg` (ленты, дедупликация Библиотеки, объединение Подписок, пагинация Поиска и Комментариев, `PlaybackReady`, Shorts, Каналы, Плейлисты).
- `input.rs` — обработчик событий пульта ДУ `handle_platform_event` (мгновенный 0 мс `OK`, контекстное меню по `Menu`/`Info`/`Green`/`Yellow`, кнопка `8` → субтитры, `0..=7|9` → перемотка, 5-кнопочный стек Shorts).
- `handlers.rs` — `ThumbnailLoader` (включая круглые аватары `64×64` `av:<cid>` в рамках лимита 96 задач), `BgTaskPool`, вспомогательные функции загрузки.
- `devmode.rs` — локальный `std`-only HTTP-сервер с QR-кодом для ввода ссылки автопродления LG Developer Mode с телефона и фонового продления сессии.
- `verify.rs` — генерация **15 эталонных 1080p-экранов** (включая `13_subscriptions.png` и `14_shorts_grid.png`) для автоматического аудита UI в CI.

### Скрипты, упаковка и CI
- `scripts/gen_font_atlas.py` — генерация расширенного шрифтового атласа Roboto (кириллица + латиница + символы).
- `scripts/gen_icon_atlas.py` — генерация атласа иконок.
- `scripts/verify_ui_parity.py` — **46 автоматических пиксельных проверок** визуального паритета по 15 мокапам.
- `packaging/webos/` — манифесты `appinfo.json` и ресурсы для сборки `.ipk`.
- `.github/workflows/webos-release.yml` — CI workflow (`test` с `cargo test`, `cargo clippy --workspace --all-targets`, `--self-test`, `verify_ui_parity.py` + `build-webos-ipk`), публикующий артефакты `rusttube-webos-ipk` и `rusttube-ui-mockups`.

---

## 4. Критические инварианты (грабли, на которые НЕЛЬЗЯ наступать повторно)

### Инвариант №1: Воспроизведение без HTTP 403, Live HLS и быстрый старт (`actions.rs` + `starfish.rs`)
- В `fetch_playback` используются актуальные списки профилей:
  - Авторизованный (`AUTHED_PLAYBACK_PROFILES`): `[TvDowngraded, TvSamsung, TvHtml5, IosProducer, VisionOs, WebEmbedded, AndroidVr]`.
  - Гостевой (`GUEST_PLAYBACK_PROFILES`): `[IosProducer, VisionOs, TvDowngraded, TvSamsung, TvHtml5, WebEmbedded, AndroidVr]`.
- Для VOD выполняется лёгкий **16 КБ** (`Range: bytes=0-16383`) probe-запрос по выбранному видеопотоку, а точный `info.stream_user_agent = profile.user_agent()` пробрасывается в `starfish.rs`.
- **Прямые эфиры (Live):** никогда не отправляются в `run_mp4_loop` (live DASH без `sidx` роняет Starfish). Если профиль вернул `is_live == true` без `hlsManifestUrl`, вызывается `fetch_live_hls_manifest` (`IosProducer` → `VisionOs` → `Ios` → `TvHtml5`), очищаются `video_streams`/`audio_streams` и воспроизведение идёт строго через `run_hls_loop`.
- **Каналы и Shorts:** `browse_channel` всегда запрашивает шапку, баннер и вкладки через `ClientProfile::Web` (+ лёгкая авторизованная проверка `is_subscribed` через `TvHtml5` при `tab_params.is_none()`); вкладка Shorts использует персонализированную ленту из `FEwhat_to_watch` + нативный `/youtubei/v1/reel/reel_watch_sequence` (5-колоночная 9:16 сетка и бесконечная подгрузка).
- **Быстрый старт и seek:** `/youtubei/v1/next` и TV tracking вынесены с критического пути в фоновый `WatchDetailsReady`; в `starfish.rs` `a_init` грузится параллельно с `v_init`, а перемотка/SponsorBlock использует per-seek `SeekCancelToken` и in-queue fast-skip.

### Инвариант №2: Кросс-девайсная история просмотров YouTube (ТВ ↔ Телефон)
- Медиапотоки выбираются по цепочке профилей Спринта P3 (`AUTHED_PLAYBACK_PROFILES`: `TvDowngraded` → `TvSamsung` → `TvHtml5` → `IosProducer` → `VisionOs` → `WebEmbedded` → `AndroidVr`; гостевой режим — `GUEST_PLAYBACK_PROFILES`), но для записи в историю аккаунта YouTube **`playbackTracking` ОБЯЗАН быть привязан к авторизованному `TVHTML5` и общему `cpn`**:
  1. `fetch_playback` генерирует 16-символьный `cpn` (`generate_cpn`), передаёт его в `player`, сохраняет в `info.tracking_cpn`, и при `self.is_signed_in() && profile != ClientProfile::TvHtml5` делает отдельный авторизованный `ClientProfile::TvHtml5` запрос `/youtubei/v1/player` с тем же `cpn` — перезаписывая **только** `info.playback_url` и `info.watchtime_url` (не трогая `video_streams`, `audio_streams`, `stream_user_agent`).
  2. `report_playback_start` и `report_watchtime` отправляются через `execute_tv_authed_get` (`Authorization: Bearer`, `X-Goog-Visitor-Id`, `X-YouTube-Client-Name`, `X-YouTube-Client-Version`, `Origin`, `Referer`) с автообновлением протухшего OAuth-токена на `401`/`403`.
  3. Параметры `/api/stats/watchtime` добавляются через `append_param_if_missing` (без дублирования ключей): `ver=2`, `cpn`, `docid`, `ns=yt`, `el=leanback`, `c=TVHTML5`, `cver`, `cbr=Cobalt`, монотонный `rt` (реальные секунды с начала просмотра), `st <= et`, `cmt`, `len`, `state`, `muted=0`, `volume=100`, `lact=0`, `final={0|1}`.
  4. В `main.rs`: первый пинг уходит через **5 секунд**, далее каждые **30 секунд**, при перемотке назад или скачке > 45с `last_watchtime_pos` сбрасывается (чтобы не было `st > et`), асинхронный flush на **Pause**, **Background** (кнопка Home webOS), **Back/Stop**, **Ended**, и **СИНХРОННЫЙ** flush на `PlatformEvent::Quit` (иначе ОС убьёт фоновый поток до отправки запроса).
  5. **Двустороннее резюме (Телефон → ТВ):** в `PlaybackReady` позиция резюме вычисляется как `local_resume.max(server_resume)`, где `server_resume = item.watched_progress * info.length_secs` (при `0.01 < watched_progress < 0.96`).

### Инвариант №3: Производительность Mali-450 и сглаженный фокус
- Нативная EGL-поверхность рендерится в **1280×720** с бесплатным аппаратным апскейлом webOS LSM до 1080p/4K (не возвращать 1080p нативный рендер!).
- Лимит VRAM-кеша текстур миниатюр и аватаров — **24 МБ** с LRU-вытеснением.
- Для залитых скруглённых прямоугольников используется быстрый 9-slice `circle_tex`, **НО** для обводки фокуса (`stroke`) с `radius >= 2px` **обязательно** использовать гладкий `SdfRect` — иначе рамки фокуса превращаются в грубые прямоугольники.
- В фрагментном шейдере шрифтов обязательно `highp` для UV, иначе кириллица на Mali-450 размывается и искажается; при переносе строк сохранять epsilon `+2px` для `max_width`.
- Количество потоков декодирования миниатюр ограничено **2 воркерами**, очередь загрузки ограничена **96 задачами**.

### Инвариант №4: Заголовки видео, пульт LG, главы и DevMode
- **Заголовок видео:** если `/youtubei/v1/player` вернул пустой `title` или сырой `video_id`, `PlaybackReady` обязан подставлять `title` и `channel_name` из карточки `active_video_item`.
- **Мгновенный `OK` (0 мс):** `KeyDown(Select)` обрабатывается немедленно без ожидания `KeyUp` и без `select_hold_start`. Контекстное меню карточки открывается по кнопкам `Menu` / `Info` / `Green` / `Yellow`.
- **Кнопка EXIT на пульте LG:** обязана транслироваться в `PlatformEvent::Quit` (выход из приложения), а не в `RemoteKey::Back`.
- **Кнопка `8` на пульте:** быстрое переключение субтитров в плеере с тостом (`0..=7 | 9` — перемотка на `d * 10%`).
- **Главы видео:** на сфокусированном сикбаре подсвечивается сегмент текущей главы, `OK`/`Up` открывает `PlayerPanel::Chapters`, `CH+`/`CH-` мгновенно переключают главы.
- **LG DevMode автопродление (`devmode.rs`):** на телевизоре поднимается минимальный локальный HTTP-сервер с QR-кодом; пользователь с телефона отправляет свою ссылку `https://developer.lge.com/secure/ResetDevModeSession.dev?sessionToken=...`, которая сохраняется только локально в `AppConfig`.

---

## 5. Процесс разработки и проверки в CI

1. **Прямые коммиты в `main`** (предпочтение владельца репозитория — не оставлять незавершённые PR и всегда доводить сборку до зелёного CI).
2. После каждого изменения обязательно дождаться прохождения workflow **`webOS 3.5 CI & Release`** (`.github/workflows/webos-release.yml`):
   - Джоб **`test`**: запускает `cargo test --workspace`, `cargo clippy --workspace --all-targets`, `--self-test`, генерацию 15 1080p-мокапов (`verify.rs`) и 46/46 проверок `scripts/verify_ui_parity.py`.
   - Джоб **`build-webos-ipk`**: кросс-компилирует бинарник под ARMv7 webOS 3.5 (старый `rustc`) и собирает готовый `rusttube-webos-ipk`.
3. При правке UI, палитры, отступов или шрифтов обязательно проверяй, что все 42 проверки `verify_ui_parity.py` остаются зелёными (или осознанно обновляй эталон, если меняется дизайн по запросу пользователя).
