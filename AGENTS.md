# AGENTS.md — FixPack

## О проекте

FixPack — приложение для ручного и ИИ-ассистентского создания и редактирования сборок
Minecraft: граф модов и зависимостей, поиск конфликтов, просмотр предметов/рецептов,
редактор цепочек квестов.

Текущий этап — **MVP 1 + квесты FTB Quests**. Реализован локальный анализ:
инстансы Prism/MultiMC и папки с модами (NeoForge, Forge, Fabric), граф зависимостей,
статический отчёт проблем, индекс предметов/рецептов, эвристики повторов функционала,
MCP-сервер для вердиктов ИИ, ручные решения пользователя, экспорт отчёта; а также
импорт, редактирование и валидация книг квестов FTB Quests (SNBT, 1.20.x/1.21.x).

## Стек

- **Ядро:** Rust (`crates/fixpack-core`), без зависимости от Tauri и UI. Для загрузки
  сборок используется `reqwest` (blocking, `rustls-no-provider`) + `rustls`/ring как
  криптопровайдер (ring-only, без aws-lc/QUIC; HTTP/2 выключен — скачивания
  последовательные). Ключ CurseForge API хранится в OS keyring через `keyring` 3.6
  (`sync-secret-service` на Linux — Secret Service/dbus-secret-service, для сборки нужны
  заголовки libdbus-1-dev; `windows-native`/`apple-native` подключены target-gated для
  кросс-платформенных бандлов).
- **MCP-сервер:** Rust (`crates/fixpack-mcp`), stdio (JSON-RPC 2.0) + запасной HTTP-режим;
  зависит только от `fixpack-core` и `serde_json`.
- **Оболочка:** Tauri 2 (`src-tauri`), IPC-команды, диалоги, запуск sidecar `fixpack-mcp`.
- **UI:** React 19 + TypeScript + Vite, граф на `@xyflow/react`.
- **Пакетный менеджер:** pnpm. Запуск Tauri — `cargo tauri` (CLI установлен глобально).

## Структура

```
README.md                  # обзор, быстрый старт, ограничения
crates/fixpack-core/       # всё, что не зависит от Tauri
  src/domain/              # чистые сущности и правила, без I/O
    version.rs             # VersionRange: Maven-диапазоны (NeoForge) и Fabric-предикаты
    metadata.rs            # LoaderKind, DependencyKind, Dependency, JarFingerprint, ModDescriptor
    pack.rs                # PackInfo, PackMod, LoadedPack, PackFormat
    quest/                 # домен квестов FTB Quests: книга/главы/квесты/задачи/награды,
                           # RawTag, hex-id, lang-модель (mod.rs); таблицы наград (reward_table.rs);
                           # правила валидации и QuestIssue (validate.rs)
    issue.rs               # Issue, IssueKind, Severity
    analysis.rs            # analyze/analyze_with_items -> PackAnalysis
    items.rs               # дубли, правила CATEGORIES, jar-сигнатуры, Jaccard, IndexSimilarity
    overlap_review.rs      # вердикты ИИ: ReviewVerdict, OverlapReview, apply_review
    performance.rs         # статические правила FPS: ClientConfigSnapshot, PerformanceRule/Finding/Report
    spark.rs               # Spark JSON: SparkProfileSummary, Hotspot, HotspotSource, ModShare, корреляция модов
  src/adapters/            # чтение файлов и внешних форматов
    pack.rs                # детект формата, чтение mmc-pack.json, список jar
    jar.rs                 # чтение jar (zip), загрузчик, Jar-in-Jar, JarFingerprint, кэш метаданных
    fabric.rs              # парсер fabric.mod.json
    neoforge.rs            # парсер META-INF/(neoforge.)mods.toml
    snbt.rs                # SNBT-парсер/писатель FTB (порядок, комментарии, round-trip)
    quest_book.rs          # импорт/сохранение книги квестов: снимки, конфликты, бэкапы, атомарная запись
    client_config.rs       # чтение options.txt и shaderpacks/ в ClientConfigSnapshot
    spark.rs               # чтение полного JSON-экспорта Spark (spark.lucko.me ?raw=1&full=1), SparkError
    index.rs               # поиск/чтение fixpack-index.json, кэш по sha1
    review.rs              # чтение/запись fixpack-overlaps-review/manual.json
    fingerprint.rs         # дешёвый отпечаток входов анализа (mtime/size)
    sha1.rs                # потоковый SHA-1 для ключей кэша (не для безопасности)
  src/application.rs       # сценарии load_and_analyze*, save_ai_*, save_overlap_decision*, книги квестов, analyze_fps*, analyze_spark*
  src/lib.rs               # публичные реэкспорты fixpack-core
  tests/                   # интеграционные тесты через временные фикстуры
    quests.rs              # импорт/сохранение книги квестов, round-trip, конфликты, бэкапы
    performance.rs         # analyze_fps, правила производительности и чтение конфигов
    spark.rs               # analyze_spark, разбор профиля, корреляция модов, ошибки форматов
crates/fixpack-mcp/        # MCP-сервер (stdio + HTTP fallback): транспорт + кэш анализа
  src/lib.rs               # JSON-RPC диспетчер, инструменты, кэш PackAnalysis, HTTP-транспорт
  src/main.rs              # CLI: --pack, --index, --cache-dir, --http
  tests/mcp.rs             # тесты протокола, инструментов, HTTP и stdio
src-tauri/                 # композиция: Tauri-команды, capabilities, конфиг, app-cache
  src/lib.rs               # analyze_pack, analyze_fps, analyze_spark, save_overlap_decision, save_report, install_pack/cancel_install + keyring/книга квестов
  src/mcp.rs               # запуск/остановка/статус sidecar fixpack-mcp
scripts/
  stage-mcp-sidecar.sh     # staged-бинарник fixpack-mcp для Tauri externalBin
src/                       # React-фронтенд
  lib/types.ts             # типы ответа ядра (синхронны с serde camelCase)
  lib/ipc.ts               # все вызовы invoke/диалогов — только здесь
  lib/questEditor.ts       # reducer undo/redo, конструкторы квестов, дублирование с переводами
  lib/layout.ts            # раскладка графа (слои по глубине зависимостей)
  lib/format.ts            # русские подписи, склонения
  lib/report.ts            # Markdown/JSON отчёт
  components/              # Welcome, ImportPack, PackHeader, ModGraph, ModNodeView, ModsTab,
                           # ModDetails, ItemsTab, OverlapsTab, McpPanel, IssuesTab,
                           # QuestsTab (вкладка «Квесты»: канвас, инспектор, валидация, бэкапы),
                           # PerformanceTab (вкладка «Производительность»: сводка конфига, рекомендации,
                           # Spark-профиль)
  App.tsx, styles.css
tools/fixpack-export/      # Gradle multi-project: common + NeoForge-мод /fixpack export (1.20.1, 1.21.1) + README
docs/                      # PLAN.md, INDEX_FORMAT.md, OVERLAP_REVIEW_FORMAT.md, MCP.md, ARCHITECTURE.md, QUESTS_FORMAT.md, PERFORMANCE_RULES.md
```

## Границы слоёв

Зависимости направлены только внутрь: `adapters → domain`, `application → adapters + domain`,
`src-tauri → fixpack-core`, `fixpack-mcp → fixpack-core`.

- `domain/*` не импортирует adapters, application, Tauri, serde_json/zip/toml и не делает I/O.
  Serde-производные на выходных DTO допустимы, но без логики сериализации.
- `adapters/*` превращает файлы в доменные типы; ошибки адаптеров (`PackLoadError`, `JarError`,
  `IndexLoadError`, `ReviewError`, `QuestBookError`, `ClientConfigError`, `SparkError`) не протекают наружу — `application` мапит их в `ImportError`
  (ошибки индекса не валят импорт: попадают в `ItemIndexView.error`/`error_kind`).
- `application.rs` — сценарии `load_and_analyze*`, `save_ai_verdict*`,
  `save_ai_suggested_pair*`, `save_overlap_decision*`, книги квестов (`load_quest_book`,
  `preview_quest_book_save`, `save_quest_book`, `list_quest_backups`, `restore_quest_backup`,
  `validate_quest_book`), производительность (`analyze_fps*`, `analyze_spark*`); оркестрация без
  бизнес-правил.
- `crates/fixpack-mcp` — транспортная оболочка (JSON-RPC, инструменты, HTTP) с внутренним
  кэшем `PackAnalysis` по отпечатку входов; вызывает только сценарии `fixpack-core`,
  логики анализа не содержит.
- `src-tauri` — только тонкие команды, app-cache root для кэшей индекса и jar, регистрация
  плагинов и управление процессом `fixpack-mcp` (`mcp.rs`), без логики анализа.
- Фронтенд не знает о Rust-модулях, только о JSON-типах из `src/lib/types.ts`.
  При изменении serde-структур обновляй `types.ts` синхронно.

## Команды

```bash
pnpm install              # зависимости фронтенда
pnpm tauri dev            # запуск приложения (Vite + Tauri)
pnpm dev                  # только Vite (без Tauri IPC не работает анализ)
pnpm build                # tsc --noEmit + vite build
cargo test -p fixpack-core
cargo build --release -p fixpack-mcp  # release-бинарь для реальной работы
cargo test -p fixpack-mcp
bash scripts/stage-mcp-sidecar.sh debug  # staged sidecar для cargo check/test -p fixpack
cargo check -p fixpack    # компиляция Tauri-оболочки
cargo check -p fixpack-mcp
cargo fmt --all -- --check
cargo tauri build         # сборка бандла
cd tools/fixpack-export && ./gradlew build  # export-мод: JDK 17/21, первая сборка с сетью
```

Перед завершением правок: `pnpm build` (если менялся фронтенд) и
`cargo test -p fixpack-core` (если менялось ядро). Для изменений в `fixpack-mcp`
дополнительно `cargo test -p fixpack-mcp` и `cargo check -p fixpack-mcp`; для `src-tauri` —
`bash scripts/stage-mcp-sidecar.sh debug` и `cargo check -p fixpack` (а также
`cargo test -p fixpack`).

## Соглашения

- Идентификаторы, имена файлов и код — на английском.
- UI, сообщения об ошибках и `Issue.message` — на русском.
- Ошибки — явные enum-типы (`ImportError`, `PackLoadError`, `JarError`, `IndexLoadError`,
  `ReviewError`, `QuestBookError`, `ClientConfigError`, `SparkError`), не строки-заглушки.
- Неизвестные версии/диапазоны не должны давать ложных конфликтов: `VersionRange::Unparsed`
  и `None` в `matches()` означают «проверить нельзя», а не «не подходит».
- Встроенные цели зависимостей (`minecraft`, `neoforge`/`forge`, `fabricloader`, `java`)
  не считаются модами и проверяются по версии из `mmc-pack.json`, если она известна.
- Минимальный дифф, без мёртвого кода, закомментированных блоков и TODO без пометки.
- Новые зависимости (cargo/pnpm) — только с согласия пользователя.
- Секреты (будущий API-ключ CurseForge) — только в OS keyring, не в конфигах и не в git.

## Реализовано (v0.1-прототип)

- Детект: инстанс Prism/MultiMC (`mmc-pack.json` + `minecraft/mods`), папка с `mods/`,
  папка с jar-файлами. `.mrpack` (Modrinth) и CurseForge zip распознаются по содержимому
  манифеста и разбираются локально (`adapters/pack_archive.rs`, DTO в `domain/pack.rs`):
  проверка относительных путей/лимитов/zip-безопасности (только Stored/Deflate, symlink
  отклоняются, манифест ≤4 МиБ, ≤50k записей), валидация схемы; возвращается понятное
  сообщение с именем/версией сборки, MC, загрузчиком и числом модов.
- Движок скачивания (M4.2a, `adapters/download.rs`, сценарий `download_modrinth_mods`):
  инъектируемый `Fetch` (боевой `ReqwestFetch`, fake в тестах); байтовый кэш
  `<app-cache>/fixpack/downloads/<sha1>.jar` (хит — существующий файл с совпадающим
  размером, без перехеширования); атомарная запись tmp + rename со sweep осиротевших
  `tmp-*` в начале (single-instance); потоковая проверка SHA-1 (свой streaming `sha1`) и
  `fileSize` с ранним обрывом при превышении, лимит 512 МиБ при неизвестном размере;
  таймауты 60 с на запрос/чтение и 30 с на connect, редиректы ≤10; отмена через
  `AtomicBool` (проверяется перед каждым файлом и чанком, оставшиеся файлы помечаются
  cancelled, частичный temp удаляется); ошибки отдельных файлов не прерывают остальные;
  `env.client == unsupported` → skipped, файлы без `sha1` → failed; `ImportError::Download`.
- CurseForge API и ключ (M4.2b, `adapters/curseforge.rs`, `adapters/keyring_store.rs`,
  сценарий `download_curseforge_mods`): `GET /v1/mods/{projectID}/files/{fileID}` с
  `x-api-key` (тот же заголовок и для CDN `edge.forgecdn.net`); ретраи 429/5xx/Network —
  3 попытки с backoff 200 мс×попытка; 401 → `InvalidKey`, 403 → `Forbidden`,
  404 → `NotFound`; `allowModDistribution=false` или пустой `downloadUrl` → понятное
  сообщение «мод запрещено распространять — установите через приложение CurseForge»;
  ключ в OS keyring (`fixpack` / `curseforge-api-key`), session-ключ перекрывает keyring,
  ключ никогда не пишется в файлы; `CurseForgeDownloadReport` с флагом `optional`
  (`required=false` скачиваются), per-file изоляция `DistributionDisabled`/`NotFound`.
- Импорт сборок в инстанс (M4.3, `application::install_pack*`, `domain/pack.rs`
  `InstalledPackReport`/`InstalledFileOutcome`, `crates/fixpack-core/tests/install.rs`):
  `install_pack` собирает Prism-инстанс в новую/пустую папку (`mmc-pack.json`,
  `instance.cfg`, `minecraft/mods`, копии скачанных jar, распаковка overrides с лимитом
  1 ГиБ; overrides перекрывают пути модов); отмена во время скачивания не трогает целевую
  папку; ошибки отдельных файлов не прерывают остальные, при `failed == total` остаётся
  валидный пустой инстанс (UI предупреждает, автооткрытия нет).
  IPC: async `install_pack` (spawn_blocking) с прогрессом через
  `tauri::ipc::Channel<InstallProgress>`, `cancel_install` (single-install: второй вызов
  `install_pack` во время установки → ошибка), `save/delete/has_curseforge_api_key`
  (`OsKeyringStore`, `has` возвращает только bool, ключ не уходит во фронтенд).
  UI на Welcome: «Импортировать сборку…» (`ImportPack.tsx`) → выбор архива
  (`pickPackArchiveFile`: `.mrpack`/`.zip`) и новой/пустой папки → опциональный ключ
  CurseForge (сохранение в keyring) → прогресс (файл, счётчики, байты, отмена) → отчёт
  (счётчики, failed-файлы с причинами, предупреждение при `failed == total`) → «Открыть
  сборку» переиспользует `analyze_pack`; загрузки Modrinth/CurseForge отображаются в этом
  отчёте.
- Парсеры `fabric.mod.json` (`depends`, `recommends`, `suggests`, `breaks`, `conflicts`,
  `provides`; ленивый разбор control chars внутри JSON-строк — совместимость с Gson/Fabric
  Loader) и `mods.toml` (`[[mods]]`, `[[dependencies.<id>]]`, подстановка
  `${file.jarVersion}` из `MANIFEST.MF`; приоритет `type` над `mandatory=false`, `provides`
  алиасы толерантно строка/массив, `authors` строка ИЛИ массив;
  `META-INF/neoforge.mods.toml` — NeoForge, `META-INF/mods.toml` классифицируется по
  загрузчику сборки). Jar с `FMLModType: LANGPROVIDER`/`LIBRARY`/`GAMELIBRARY` в
  `MANIFEST.MF` и без своих метаданных молча пропускается (не мод, не `UnidentifiedJar`).
- Jar-in-Jar: Fabric `jars[].file` / `META-INF/jars/*.jar`, NeoForge
  `META-INF/jarjar/metadata.json` (`jars[].path`) с рекурсией до 5 уровней. Вложенные моды
  закрывают зависимости (по id и `provides`), но не показываются узлами графа: ребро идёт
  к родительскому моду, а в карточке зависимости указан вложенный провайдер. Jar-обёртки
  без собственных метаданных (`*-all.jar`, `*-standalone.jar`) поднимают вложенные моды
  до обычных.
- Диапазоны версий: Maven (`[1.20.1,1.21)`, `[21.1,)`, `[1.0]`, объединения, `*`;
  версия без скобок — мягкое требование, подходящее к любой версии; сравнение как в
  Maven `ComparableVersion`, включая вложенные списки после `-`; для NeoForge на
  Minecraft 1.21.1 учтена `VersionSupportMatrix` для `minecraft` 1.21 и `neoforge`
  21.0.166 и Fabric-предикаты (`>=`, `<`, `^`, `~`, `x`-wildcard, `||`, `!=`).
- Анализ: missing dependency, version mismatch, declared incompatible/discouraged,
  duplicate modId, loader mismatch, неопознанные/нечитаемые jar. Sinytra Connector
  (`connectormod`) подавляет `loaderMismatch` для Fabric-модов в Forge/NeoForge-сборке;
  `mixinextras` в Fabric-сборке — builtin с неизвестной версией (`satisfied = None`).
- Индекс предметов/рецептов: export-мод (`tools/fixpack-export/`, Gradle multi-project
  `common` + NeoForge 1.20.1/1.21.1, wrapper, CI-джоба `export-mod`, команда
  `/fixpack export`) пишет `fixpack-index.json` (снимок данных на серверном потоке,
  сериализация и атомарная запись в фоновом worker-потоке); приложение находит его в
  инстансе или берёт выбранный пользователем файл, показывает вкладку «Предметы» (поиск
  по id/названию/тегам/вкладке, фильтры по моду, тегу и творческой вкладке `creativeTab`,
  карточка с вкладкой, тегами и рецептами «как получить»/«где используется»). Разобранный
  индекс кэшируется по SHA-1 содержимого (`adapters/index.rs`, `LoadOptions.cache_dir`;
  Tauri передаёт `<app-cache>/fixpack`, кэш индекса — `index/<sha1>.json`), а метаданные
  jar с вложенными модами — в `jars/<sha1>-<loader>.json` (`adapters/jar.rs`). Без индекса
  анализ сборки работает как раньше.
- Повторы функционала:
  - дубли предметов по нормализованному имени и дубли рецептов по типу+выходам+ингредиентам
    (только между разными модами);
  - правила по каталогу `CATEGORIES` (`known_ids` и ключевые слова в id/имени; описания
    не читаются; аддоны `<известный id>_*` и библиотеки пропускаются) — `functionalOverlaps`;
  - сигнатуры jar (`adapters/jar.rs::jar_fingerprint`, `metadata::JarFingerprint`):
    не-vendored пакеты классов, пространства ресурсов `assets/data`, имена рецептов,
    mixin-конфиги и ключи `assets/<ns>/lang/en_us.json` (до 64 значений каждого вида;
    сильные совпадения — `medium`, ≥2 слабых сигнала включая ≥2 общих lang-ключа — `low`) —
    `find_jar_overlaps` добавляет пары `jar:<a>:<b>` в `functionalOverlaps` (до 50 пар);
  - пересечения по данным индекса `indexSimilarities` (IDF-взвешенный Jaccard): сильные
    пороги (теги ≥2, токены предметов ≥3, шаблоны рецептов ≥3, score 0.30) дают `medium`,
    ≥2 слабых сигнала (пороги 1/2/2, score 0.15, сумма ≥0.30) — `low`; одиночный слабый
    отбрасывается, до 50 пар; это эвристика, не `Issue`.
- ИИ-проверка повторов (1C) без сети и ключей — MCP-сервер `crates/fixpack-mcp`
  (stdio JSON-RPC 2.0; запасной HTTP-режим `--http [addr]`): инструменты `open_pack`,
  `get_pack_overview`, `list_issues`, `list_mods`, `get_mod`, `list_overlap_candidates`,
  `get_overlap_candidate`, `set_overlap_verdict`, `set_overlap_verdicts`,
  `clear_overlap_verdict`, `suggest_overlap_pair`, `remove_suggested_pair`, `search_items`,
  `get_item_recipes`. Ответы — компактный JSON с краткими проекциями, лимитами и
  пагинацией (1D); вердикты применяются к закэшированному `PackAnalysis` без повторного
  анализа (`set_overlap_verdicts` пишет пакет за одну запись). Вердикты и `suggestedPairs`
  сохраняются в `fixpack-overlaps-review.json` атомарно (существующий файл или
  `config/fixpack/`; для папки `mods` — рядом с ней); проверяются существование
  кандидата/модов, запрет `different` в `suggestedPairs`, непустое обоснование. При
  открытии/обновлении файл подхватывается автоматически, неизвестные кандидаты/пары дают
  предупреждения, `different` скрывается фильтром «Показать отклонённые ИИ». Формат —
  `docs/OVERLAP_REVIEW_FORMAT.md`, запуск/инструменты — `docs/MCP.md`.
- UI: выбор папки, обзор сборки, граф модов (слоями, фильтр «без связей»), список модов
  с поиском/фильтром статуса, предметы, повторы (фильтры уверенности/категории/решения,
  сортировка, ручные решения, панель MCP с запуском/остановкой sidecar и копированием
  stdio-конфига),
  список проблем, карточка мода с зависимостями, кнопка «Обновить» в шапке
  (перечитывает сборку и вердикты после работы агента), экспорт отчёта в `.md`/`.json`.
- Квесты FTB Quests (этап 2):
  - импорт книги из инстанса (`config/ftbquests/quests`: `data.snbt`, `chapter_groups.snbt`,
    `chapters/*.snbt`, `reward_tables/*.snbt`, плоский `lang/<locale>.snbt`); профиль
    1.20.x/1.21.x определяется по признакам, JSON5/main 26.1+ и `version != 13` —
    только чтение с объяснением; прогресс игроков хранится в мире и в книгу не входит;
  - домен (`domain/quest/`): книга/главы/квесты/задачи/награды/таблицы наград, lang-модель
    с `rawLists`, `RawCompound`/`RawTag` сохраняют порядок полей, комментарии и неизвестные
    поля, `HexId` (`%016X`, регистронезависимый) с детерминированной генерацией новых id;
    `adapters/snbt.rs` — собственный парсер/писатель SNBT (лимиты 128 МиБ/глубина 64,
    комментарии в списках/массивах, round-trip; см. `docs/QUESTS_FORMAT.md`);
  - валидация (`domain/quest/validate.rs`, `validate_quest_book`): битые ссылки, дубли id
    (вкл. таблицы наград/записи/изображения), циклы/самоссылки, недостижимые и
    заблокированные квесты, отсутствие задач/наград, нулевые количества, id предметов по
    индексу (если передан), дубли заголовков (вкл. Modern-переводы), отсутствие описания,
    наложение координат; severity error/warning/info, привязка к квесту/главе;
  - сохранение (`adapters/quest_book.rs`): preflight-дифф (`preview_quest_book_save`),
    бэкап `.fixpack-backups/<timestamp>/` (лимит 10), атомарная запись только изменённых
    файлов (`sync_all`), проверка конфликтов по SHA-1-снимкам экземпляра (`FileSnapshot` из
    `LoadedQuestBook`), повторное чтение и валидация (`QuestSaveResult.issues`),
    восстановление бэкапа через staging; round-trip без потерь (комментарии/порядок/
    неизвестные поля, вкл. комментарии внутри lang-списков);
  - IPC-команды `load_quest_book`, `preview_quest_book_save`, `save_quest_book`,
    `list_quest_backups`, `restore_quest_backup`, `validate_quest_book` и вкладка
    «Квесты» (`QuestsTab.tsx`, `questEditor.ts`): канвас `@xyflow/react` с рёбрами
    зависимостей и `quest_links`, инспектор, undo/redo, панель валидации с переходом к
    проблеме, поиск по заголовкам/id/предметам, dirty-индикатор, диалог сохранения со
    списком изменённых файлов и бэкапами; напоминание закрыть игру; редактор глав и групп:
    создание/удаление глав (генерация id и filename `chapter_<hex>`, удаление файла главы
    через preflight `removedFiles`), инспектор полей главы (заголовок/подзаголовок, группа,
    порядок, `default_quest_shape`/`default_quest_size`, filename только чтение),
    создание/переименование/удаление групп (главы удаляемой группы переходят в «Без
    группы», комментарии `chapter_groups.snbt` сохраняются); перенос квестов между главами
    (инспектор — выбор целевой главы; id, зависимости и raw сохраняются, обе главы в плане
    изменений); редактирование ссылок на квесты (`quest_links`: добавление/смена цели/
    удаление, битые видны) и изображений глав (`image`/`x`/`y`/`width`/`height`; `rotation`
    и прочие поля — raw); редактор переводов (модалка «Переводы…»: выбор локали, поиск по
    ключу/значению, правка строк и списков построчно, добавление и удаление ключей;
    предупреждение о перезаписи ключей inline-текстами объектов); редактор
    специализированных типов задач (xp/kill/dimension/stat/advancement/biome/structure/
    gamestage) и наград (xp_levels/toast/gamestage/advancement/choice/loot/random/all_table
    с `table_id` и выбором таблиц книги); валидация обязательных полей задач/наград
    (missingRequiredField).
- Статический анализ FPS (этап 4):
  - правила (`domain/performance.rs`, `performance_rules()`): 14 эвристик по рендер-модам
    (Sodium/Embeddium/Rubidium/Magnesium), OptiFine, загрузчикам шейдеров, известным тяжёлым
    модам, повторам `CATEGORIES` и настройкам `options.txt`; приоритеты/категории,
    `PerformanceFinding` с доказательствами (текущее → рекомендуемое, моды);
  - конфиги (`adapters/client_config.rs`): `options.txt` и список `shaderpacks/` только
    читаются; отсутствующие/битые значения пропускаются, ошибка чтения даёт
    `configWarnings`; OptiFine без метаданных синтезируется по имени jar (`OptiFine_*.jar`,
    `optifine.jar`);
  - сценарии `analyze_fps`/`analyze_fps_with_options` (IPC `analyze_fps`), вкладка
    «Производительность» (сводка конфига с русскими подписями, фильтры по приоритету и
    категории, чипы модов с переходом в «Моды», предупреждения конфига) и раздел
    «Производительность» в `.md`/`.json` отчёте, если анализ выполнялся; см.
    `docs/PERFORMANCE_RULES.md`;
  - Spark-профили (`domain/spark.rs`, `adapters/spark.rs`): полный JSON-экспорт
    `spark.lucko.me/<код>?raw=1&full=1` (`sparkVersion=2`, `type: sampler`, лимит 50 МиБ);
    `SparkProfileSummary` (платформа, период, TPS/MSPT/память, потоки, окна, хотспоты ≤50,
    `modShare`, `correlatedMods`; приватные поля метаданных не сохраняются), источники по
    `methodSources`/`lineSources`/`classSources` с префикс-фолбэком, сон-фреймы исключены
    из хотспотов/долей (знаменатель процентов — всё время потоков, включая сон);
    `analyze_spark`/`analyze_spark_with_options` (IPC `analyze_spark` с `instance_path` для
    корреляции модов), вкладка «Производительность» (кнопка выбора JSON, сводка, метрики
    сервера, таблица хотспотов с CSS-полосами и чипами модов через `onSelectMod`, доли по
    модам, связанные моды, окна) и раздел «Горячие точки» в `.md` (топ-20) / `spark` в
    `.json`, если профиль загружен; перф ~87 мс на 8 МБ профиле.

## Известные ограничения

- Кэш по SHA-1 есть для разобранного `fixpack-index.json` (`cacheVersion: 2` +
  `schemaVersion`, ошибки кэша игнорируются, лимит файла 128 МиБ, `<app-cache>/fixpack/index/`)
  и для метаданных jar с вложенными модами (`<app-cache>/fixpack/jars/<sha1>-<loader>.json`,
  `cacheVersion: 6` (v1 без lang-ключей, v2 без `environment`/старой классификации
  `mods.toml`, v3 без эры NeoForge, v4 без фиксов парсеров `mods.toml`/`fabric.mod.json`,
  v5 без толерантного `provides` пересчитываются), ключ включает предпочитаемый загрузчик и эру NeoForge (`neoforge`/`neoforge-47`); нечитаемые/неопознанные jar
  не кэшируются, ошибки кэша игнорируются). Отдельного кэша скачанных jar по sha1 нет,
  кроме кэша загрузок M4.2a (`<app-cache>/fixpack/downloads/<sha1>.jar`).
- Загрузки Modrinth (M4.2a): `sha512` из манифеста парсится, но не проверяется (только
  `sha1` и размер); файлы в кэше при хите не перехешируются (проверяется только размер).
- Загрузки CurseForge (M4.2b): MD5-хэши (algo 2) не проверяются; `Retry-After` из 429 не
  используется (фиксированный backoff).
- Импорт сборок (M4.3): одновременно выполняется только одна установка (второй вызов
  `install_pack` → ошибка); прогресс идёт через `tauri::ipc::Channel`; `has_curseforge_api_key`
  не возвращает ключ во фронтенд; overrides ограничены 1 ГиБ распакованного объёма;
  отмена во время скачивания не удаляет уже скачанный кэш; при `failed == total` пустой
  инстанс остаётся на диске (UI предупреждает, автооткрытия нет).
- Export-мод собирается через Gradle wrapper (`./gradlew build` из `tools/fixpack-export/`)
  и CI-джобу `export-mod` (JDK 17/21, артефакты jar); первая сборка требует сети.
  Проверка в игре на 1.20.1/1.21.1 выполняется вручную; формат и ограничения —
  `docs/INDEX_FORMAT.md`.
- Версия загрузчика/игры берётся только из `mmc-pack.json`; для обычной папки с модами
  загрузчик считается неизвестным, проверки лоадера/MC не выполняются.
- Forge-инстансы (`net.minecraftforge` в `mmc-pack.json`) распознаются: `META-INF/mods.toml`
  классифицируется по загрузчику сборки (`neoforge.mods.toml` — всегда NeoForge; в Forge —
  Forge; в NeoForge с версией 47.x/1.20.1 зависимость `forge` считается NeoForge-совместимой,
  а в NeoForge 20.2+/21.x мод только с зависимостью `forge` — это Forge-мод и даёт
  `loaderMismatch`; в Fabric-сборке голый `mods.toml` даёт NeoForge; при неизвестном
  загрузчике Forge определяет только зависимость `modId = "forge"`), `loaderMismatch`
  работает между Forge/NeoForge/Fabric (кроме Fabric-модов при установленном Sinytra
  Connector `connectormod` в Forge/NeoForge-сборке); builtin `forge` в NeoForge-сборке
  алиас на версию `neoforge` только для 47.x (1.20.1), в 20.2+/21.x не проверяется.
- В Fabric-сборке `mixinextras` считается встроенным в Fabric Loader (>=0.15) с
  неизвестной версией: несоответствие диапазона не проверяется (`satisfied = None`), а
  отсутствие mixinextras даёт «проверить нельзя», не `missingDependency` (осознанное
  ограничение для Fabric Loader <0.15).
- `conflicts` в Fabric трактуется как несовместимость по диапазону версий.
- Собственные зависимости вложенных (Jar-in-Jar / JarJar) модов не проверяются;
  вложенность глубже 5 уровней и jar-ы больше 128 МБ пропускаются.
- Поле `side` зависимостей не учитывается: проверяются и клиентские, и серверные.
- Нет поддержки Quilt и мультизагрузочных jar-ов (при наличии обоих метаданных
  выбирается один по загрузчику сборки).
- ИИ-проверка — через MCP-сервер (`fixpack-mcp`), вердикты ИИ не кэшируются в app-cache:
  они хранятся в `fixpack-overlaps-review.json` рядом со сборкой и перечитываются при
  открытии/обновлении. Ручные решения пользователя («это не конфликт» и др.) сохраняются в
  `config/fixpack/fixpack-overlaps-manual.json` (или рядом с существующим файлом),
  перекрывают ИИ и видны в UI/отчёте; для `suggestedPairs` ручные решения пока не
  поддерживаются. Битые записи в файлах дают предупреждения/ошибку записи, существующий
  повреждённый файл не перезаписывается. MCP-сервер запускается вручную из панели
  «Повторы» (sidecar в HTTP-режиме) или MCP-клиентом; автозапуска при старте нет,
  HTTP-режим только локальный, без TLS/авторизации, но `POST /mcp` требует
  `Content-Type: application/json` и отклоняет кросс-доменные запросы браузера; процесс
  останавливается кнопкой и при выходе из приложения.
- Кэш анализа MCP в памяти инвалидируется по отпечатку метаданных входов (размер+mtime;
  содержимое не читается, поэтому правка с тем же размером/mtime или только прав
  доступа может не заметиться). Ленивое `--pack` валидирует только путь, анализ — на
  первом инструменте; состояние и кэш общие для stdio/HTTP, тяжёлая работа идёт под
  отдельной очередью от `state`-мьютекса.
- Сигнатуры jar: пакеты/namespaces/имена рецептов/mixin-конфиги из central directory
  плюс ключи `assets/<ns>/lang/en_us.json` (≤1 МиБ на файл, только объект верхнего уровня,
  ≤64 ключей); сильные совпадения — `medium`, ≥2 слабых сигнала (включая ≥2 общих
  lang-ключа) — `low`. `indexSimilarities` и jar-пересечения дают `medium`/`low`
  (одиночный слабый сигнал отбрасывается), `high` — только curated-правила; эвристики не
  являются `Issue`. Правила категорий покрывают только каталог `CATEGORIES` и ключевые слова.
- Квесты: прогресс (TeamData) хранится в мире, не в книге — FixPack его не читает и не
  трогает. Книги `main` 26.1+ (JSON5/split-lang) и с `version != 13` открываются только на
  чтение. Редактор поддерживает базовые операции: создание/удаление/дублирование квестов
  (для Modern-книг переводы дублируются под новые ключи), зависимости, задачи и награды,
  включая специализированные типы из блока «Реализовано»; неизвестные типы задач/наград —
  только raw-просмотр. Не реализовано: редактирование специализированных типов location/fluid/
  observation/interaction/custom/currency/energy (поля сохраняются в raw; raw-просмотр
  есть только у неизвестных типов); переименование filename главы не поддерживается
  (read-only, имя генерируется при создании); массовая чистка устаревших ключей перевода
  не реализована.
  Канвас рендерит выбранную главу (вся книга разом не выводится) и не показывает
  изображения глав; raw-поля изображений (rotation/цвет/клик) и `autofocus`/прочие поля
  глав не редактируются (raw-редактора глав в UI нет); lang-правки Modern-книги идут
  через inline-значения (ядро раскладывает по lang).
- Производительность: правила — эвристики без обещаний прироста FPS и без измерений;
  конфиги только читаются, автоприменения нет.
- `sodium-options.json`, `embeddium-options.json`, `iris.properties` не читаются (нет полей
  в снимке и правил); проверки `environment` (клиентские/серверные моды) отложены.
- Spark-профили: поддерживается только полный JSON-экспорт
  `spark.lucko.me/<код>?raw=1&full=1` (`sparkVersion=2`, `type: sampler`); `.sparkprofile`
  (protobuf), lite-экспорт без `threads`, heap/health и старый gzip-JSON v1.x отклоняются
  понятной ошибкой с подсказкой. Spark не измеряет FPS: клиентский профиль показывает
  горячие точки потоков клиента (включая рендер-поток); TPS/MSPT — серверные метрики
  (в клиентском профиле относятся к встроенному серверу и могут отсутствовать).

## Дорожная карта

Подробный план — `docs/PLAN.md`. Текущий порядок работ: п.4 (оптимизация FPS) — в работе
(остатки: Spark-логи §6.2, sodium/iris-конфиги, environment); затем хвосты квестов
(п.3, см. ограничения), затем конфликты v2/ИИ (п.5). M4 (п.2) закрыт (M4.1/M4.2a/M4.2b/M4.3).

1. **Индекс предметов + повторы функционала** — DoD закрыт (export-мод 0.2.0 с
   `creativeTab`, кэш по sha1, фильтры предметов и повторов, Jaccard, сигнатуры jar с
   lang-ключами, многосигнальный скоринг с `low`, MCP-сервер вердиктов ИИ, ручные
   решения). Этап 1D (токен-эффективность MCP) закрыт; следующий шаг — остатки этапа 2 (см. ограничения).
2. **M4:** импорт `.mrpack` (Modrinth) и CurseForge zip — закрыт: разбор манифестов
   (M4.1), движок скачивания Modrinth (M4.2a), CurseForge API/keyring (M4.2b), сборка
   инстанса, IPC/UI и доки (M4.3); следующий шаг — конфликты v2/ИИ (п.5).
3. **Квесты FTB Quests (1.20.x/1.21.x)** — основная часть реализована: домен, SNBT-адаптер,
   импорт/валидация, редактор базовых и специализированных типов задач/наград, главы и
   группы, переносы квестов между главами, ссылки и изображения глав, редактор переводов,
   бэкапы и восстановление; остатки — мелочи в ограничениях.
4. **Оптимизация под FPS:** статические правила, конфиги, вкладка «Производительность» и
   Spark-профили (полный JSON) готовы; остаются логи (§6.2), sodium/embeddium/iris-конфиги
   и environment-проверки.
5. **Конфликты v2** и **ИИ-ассистент** (tool-calling к графу и индексу).
