# FixPack

FixPack — приложение для анализа сборок Minecraft (NeoForge, Forge, Fabric): строит граф модов и
зависимостей, находит несовместимости и пропущенные зависимости, читает индекс предметов и
рецептов из export-мода, ищет дубли и повторы функционала и готовит отчёт. Работает локально,
без запуска игры, сетевых вызовов и API-ключей.

Текущий этап — **MVP 1 + квесты FTB Quests**: импорт сборки, граф модов, статический отчёт
проблем, индекс предметов/рецептов, эвристики повторов функционала и опциональная проверка
вердиктов внешним ИИ-агентом через MCP-сервер `fixpack-mcp`; импорт, редактирование и
валидация книг квестов FTB Quests (SNBT, 1.20.x/1.21.x) и статический анализ
производительности.

## Возможности

- **Импорт сборки.** Инстанс Prism/MultiMC (`mmc-pack.json` + `minecraft/mods`), папка с
  `mods/` или папка с jar-файлами. Архивы `.mrpack` и CurseForge zip распознаются и
  отклоняются с понятным сообщением «следующий этап».
- **Метаданные модов.** `fabric.mod.json` (`depends`, `recommends`, `suggests`, `breaks`,
  `conflicts`, `provides`) и `mods.toml` (`[[mods]]`, `[[dependencies.<id>]]`,
  подстановка `${file.jarVersion}` из `MANIFEST.MF`; `mods.toml` классифицируется по
  загрузчику сборки). Поддерживается Fabric Jar-in-Jar и
  NeoForge JarJar до 5 уровней вложенности.
- **Статический анализ.** Пропущенные зависимости, несовпадение версий (Maven-диапазоны
  NeoForge и Fabric-предикаты), заявленные несовместимости, дубли `modId`, несовпадение
  загрузчика, неопознанные и нечитаемые jar. Версии игры/загрузчика берутся из
  `mmc-pack.json`, если он есть.
- **Граф модов.** Слои по глубине зависимостей, фильтр «Показывать моды без связей»,
  карточка мода с зависимостями; вложенные провайдеры показываются в зависимости, но не
  отдельными узлами.
- **Индекс предметов и рецептов.** Export-мод (`tools/fixpack-export/`) командой
  `/fixpack export` пишет `fixpack-index.json`. Приложение находит его в инстансе или
  берёт выбранный пользователем файл, кэширует разобранный индекс по SHA-1 содержимого и
  показывает вкладку «Предметы» с поиском по названию/ID/тегу/вкладке, фильтрами по моду,
  тегу и творческой вкладке, выдачей по 500 строк с кнопкой «Показать ещё», тегами и
  рецептами «как получить» / «где используется».
- **Повторы функционала.**
  - дубли предметов по нормализованному имени и дубли рецептов по типу, выходам и
    ингредиентам — только между разными модами;
  - правила по каталогу категорий (`CATEGORIES`: `known_ids` и ключевые слова в
    `modId`/имени; описания не читаются; аддоны и библиотеки пропускаются);
  - сигнатуры jar: пакеты классов, пространства ресурсов, имена рецептов и mixin-конфиги
    из central directory (без распаковки) — пары `jar:<a>:<b>` с уверенностью `medium`;
  - пересечения по данным индекса: IDF-взвешенный Jaccard по тегам, токенам предметов и
    шаблонам рецептов (порог 0.30, до 50 пар, `medium`).
- **ИИ-проверка повторов (1C).** Без сети и ключей: внешний ИИ-агент подключается к
  MCP-серверу `fixpack-mcp` (stdio; запасной HTTP-режим) и через инструменты читает
  сборку, кандидатов правил/jar/Jaccard и индекс, сохраняет вердикты и `suggestedPairs` в
  `fixpack-overlaps-review.json`. Ручные решения пользователя сохраняются отдельно и
  перекрывают ИИ; кнопка «Обновить» перечитывает сборку и вердикты. Форматы —
  `docs/OVERLAP_REVIEW_FORMAT.md`, запуск и инструменты — `docs/MCP.md`.
- **Производительность.** Вкладка «Производительность»: статический анализ по модам и
  клиентским настройкам (`options.txt`, `shaderpacks/`), 14 правил с приоритетом и
  категорией, сводка конфига, фильтры, переход к моду и предупреждения конфига. Файлы
  только читаются; это эвристики без обещаний прироста FPS
  (`docs/PERFORMANCE_RULES.md`).
- **Spark-профиль.** Импорт полного JSON-экспорта `spark.lucko.me/<код>?raw=1&full=1`:
  сводка платформы и периода, серверные метрики TPS/MSPT/память (если есть), горячие
  точки с CSS-полосами и переходом к моду, доли по модам, связанные моды сборки и окна
  времени. Всё обрабатывается локально; Spark не измеряет FPS — клиентский профиль
  показывает горячие точки потоков клиента, включая рендер-поток. См. §4
  `docs/PERFORMANCE_RULES.md`.
- **UI и отчёт.** Вкладки «Граф», «Моды», «Предметы», «Повторы», «Квесты»,
  «Проблемы», «Производительность»; на вкладке
  «Повторы» — фильтры по уверенности, категории и решению, сортировка (по уверенности,
  названию или сначала без решения); экспорт отчёта в `.md` или `.json`.

## Стек

- **Ядро:** Rust (`crates/fixpack-core`), не зависит от Tauri и UI.
- **MCP-сервер:** Rust (`crates/fixpack-mcp`), stdio + запасной HTTP-транспорт; зависит
  только от `fixpack-core` и `serde_json`.
- **Оболочка:** Tauri 2 (`src-tauri`), IPC-команды, плагин диалогов и запуск sidecar
  `fixpack-mcp` из UI.
- **UI:** React 19, TypeScript, Vite, граф на `@xyflow/react`.
- **Пакетный менеджер:** pnpm.

## Структура

```
README.md                    # обзор, быстрый старт, ограничения
AGENTS.md                    # соглашения и границы слоёв для разработки
crates/fixpack-core/
  src/domain/                # чистые сущности и правила без I/O
    version.rs               # VersionRange: Maven-диапазоны и Fabric-предикаты
    metadata.rs              # LoaderKind, DependencyKind, Dependency, JarFingerprint
    pack.rs                  # PackInfo, PackMod, LoadedPack, PackFormat
    issue.rs                 # Issue, IssueKind, Severity
    analysis.rs              # analyze/analyze_with_items -> PackAnalysis
    items.rs                 # дубли, CATEGORIES, jar-пересечения, Jaccard, IndexSimilarity
    overlap_review.rs        # вердикты ИИ: ReviewVerdict, OverlapReview, apply_review
  src/adapters/              # чтение файлов и внешних форматов
    pack.rs                  # детект формата, mmc-pack.json, список jar
    jar.rs                   # чтение jar, Jar-in-Jar/JarJar, JarFingerprint, кэш метаданных
    fabric.rs                # парсер fabric.mod.json
    neoforge.rs              # парсер META-INF/(neoforge.)mods.toml
    index.rs                 # поиск/чтение fixpack-index.json, кэш по SHA-1
    review.rs                # чтение/запись fixpack-overlaps-review/manual.json
    fingerprint.rs           # дешёвый отпечаток входов анализа (mtime/size)
    sha1.rs                  # собственный потоковый SHA-1 для ключей кэша
  src/application.rs         # сценарии load_and_analyze*, save_ai_*, save_overlap_decision*
  src/lib.rs                 # публичные реэкспорты fixpack-core
  tests/                     # интеграционные тесты на временных фикстурах
crates/fixpack-mcp/
  src/lib.rs                 # JSON-RPC MCP-диспетчер, инструменты, HTTP-транспорт
  src/main.rs                # CLI: stdio/--http, --pack, --index, --cache-dir
  tests/mcp.rs               # тесты протокола, инструментов, HTTP и stdio-бинарника
src-tauri/                   # Tauri-команды, capabilities, конфиг, app-cache
  src/lib.rs                 # analyze_pack, save_report, save_overlap_decision
  src/mcp.rs                 # запуск/остановка/статус sidecar fixpack-mcp
scripts/
  stage-mcp-sidecar.sh       # staged-бинарник fixpack-mcp для Tauri externalBin
src/                         # React-фронтенд
  lib/types.ts               # типы ответа ядра (синхронны с serde camelCase)
  lib/ipc.ts                 # все invoke и диалоги — только здесь
  lib/layout.ts              # раскладка графа по слоям
  lib/format.ts              # русские подписи и склонения
  lib/report.ts              # Markdown/JSON отчёт
  components/                # Welcome, PackHeader, ModGraph, ModNodeView, ModsTab,
                             # ModDetails, ItemsTab, OverlapsTab, McpPanel, IssuesTab
  App.tsx, styles.css
tools/fixpack-export/        # Gradle-проект: common + NeoForge-мод /fixpack export (1.20.1, 1.21.1)
docs/
  ARCHITECTURE.md            # слои, поток данных, точки расширения
  PLAN.md                    # план этапов и статус MVP 1
  INDEX_FORMAT.md            # формат fixpack-index.json
  OVERLAP_REVIEW_FORMAT.md   # формат хранения вердиктов ИИ и ручных решений
  MCP.md                     # запуск и инструменты fixpack-mcp
```

Подробное описание слоёв и потока данных — `docs/ARCHITECTURE.md`.

## Быстрый старт

Нужны Rust, Node.js с pnpm, системные зависимости Tauri 2 и глобально установленный CLI
`cargo tauri`. Для export-мода дополнительно нужны JDK 17 и 21 (Gradle wrapper уже в
репозитории, первая сборка требует сети; см. ниже).

```bash
pnpm install              # зависимости фронтенда
pnpm tauri dev            # запуск приложения (Vite + Tauri)
pnpm build                # tsc --noEmit + vite build
cargo test -p fixpack-core
cargo build --release -p fixpack-mcp # release-бинарь для реальной работы
cargo test -p fixpack-mcp
bash scripts/stage-mcp-sidecar.sh debug  # staged sidecar для Tauri externalBin
cargo check -p fixpack    # проверка Tauri-оболочки
cargo test -p fixpack
cargo check -p fixpack-mcp
cargo fmt --all -- --check
```

`pnpm dev` поднимает только Vite — без Tauri IPC анализ сборки работать не будет.
Сборка бандла: `cargo tauri build`. В `Cargo.toml` dev-профиль частично оптимизирован
(`opt-level = 1`, зависимости — `2`), чтобы `cargo tauri dev` и debug-sidecar были
быстрее при сохранении быстрой пересборки; для реальной работы с MCP-сервером всё равно
рекомендуется release-бинарь `target/release/fixpack-mcp` (подробности и замеры —
в `docs/MCP.md`).

## Export-мод и индекс предметов

Исходники мода лежат в `tools/fixpack-export/`: корневой Gradle-проект с общим модулем
`common/` и подпроектами `neoforge-1.20.1/` (JDK 17) и `neoforge-1.21.1/` (JDK 21).
В репозитории есть Gradle wrapper, первая сборка требует сети:

```bash
cd tools/fixpack-export
./gradlew build
# jar-файлы: neoforge-1.21.1/build/libs/fixpack_export-0.2.0.jar
#            neoforge-1.20.1/build/libs/fixpack_export-0.2.0.jar
```

Скопируйте jar в папку `mods` сборки, запустите игру и выполните команду `/fixpack export`
(нужны права оператора — в одиночной игре это включённые читы). Файл появится:

- клиентский инстанс: `<game dir>/fixpack-index.json`;
- выделенный сервер: `<game dir>/config/fixpack/fixpack-index.json`.

После этого откройте сборку в FixPack — вкладка «Предметы» подхватит файл (или укажите его
кнопкой выбора файла). Индекс — снимок на момент команды; после изменения сборки пересоздайте
его. Поле `creativeTab` (фильтр по творческой вкладке в UI) пишет export-мод 0.2.0+;
старые индексы без него открываются как раньше. Формат и ограничения — `docs/INDEX_FORMAT.md`,
сборка мода — `tools/fixpack-export/README.md`.

## Отчёт и ИИ-проверка

- **Отчёт.** Кнопка «Экспорт отчёта» в шапке сборки открывает сохранение `.md` или `.json`
  (формат определяется расширением). JSON-отчёт не включает полные списки `items`/`recipes`,
  чтобы не раздувать файл; сводка, проблемы, моды, повторы и вердикты остаются.
- **ИИ-проверка через MCP.** На вкладке «Повторы» панель MCP позволяет запустить
  sidecar `fixpack-mcp` в HTTP-режиме (`127.0.0.1:7147` или следующий свободный порт),
  остановить его и скопировать готовый stdio-конфиг для внешнего агента. Можно также
  запускать сервер вручную (`fixpack-mcp --pack <path>` или `--pack` + инструмент
  `open_pack`; для HTTP — `--http 127.0.0.1:7147`). Агент вызывает краткие списки
  (`list_overlap_candidates`, `list_issues`, `list_mods`), сохраняет вердикты пакетно
  (`set_overlap_verdicts`), предлагает пары, ищет по индексу и др.; ответы — компактный
  JSON с лимитами и пагинацией. Вердикты и предложенные пары сохраняются в
  `fixpack-overlaps-review.json` рядом со сборкой. После работы агента нажмите
  «Обновить» в шапке FixPack: отклонённые (`different`) скрываются фильтром «Показать
  отклонённые ИИ», предложенные пары показываются отдельным блоком. Ручные решения
  пользователя на карточках сохраняются в `fixpack-overlaps-manual.json` и имеют
  приоритет. Формат — `docs/OVERLAP_REVIEW_FORMAT.md`, инструменты и протокол —
  `docs/MCP.md`.

## Ограничения текущего этапа

- Нет импорта `.mrpack`/CurseForge zip, разбора логов и встроенного
  ИИ-ассистента — это следующие этапы (`docs/PLAN.md`). Spark-профили поддерживаются
  только в полном JSON-экспорте `spark.lucko.me/<код>?raw=1&full=1` (`.sparkprofile`
  protobuf, lite-экспорт, heap/health и старый gzip v1.x отклоняются с подсказкой); Spark
  не измеряет FPS, а TPS/MSPT — серверные метрики. Книги квестов FTB Quests
  поддерживаются базово:
  импорт, редактор, валидация и бэкапы реализованы; не реализованы создание/правка глав и
  групп, переносы квестов между главами, редактирование `quest_links`/`images`, редактор
  переводов и специализированные типы задач/наград (подробнее — `docs/QUESTS_FORMAT.md`).
- Кэш по SHA-1 есть для разобранного `fixpack-index.json` (`<app-cache>/fixpack/index/`,
  лимит 128 МиБ) и метаданных jar вместе с вложенными модами (`<app-cache>/fixpack/jars/`,
  ключ — SHA-1 файла + предпочитаемый загрузчик + эра NeoForge (`neoforge`/`neoforge-47`),
  `cacheVersion: 4`). Ошибки кэша и битые
  файлы кэша игнорируются, нечитаемые/неопознанные jar не кэшируются; кэша самих скачанных
  jar по sha1 нет.
- Export-мод NeoForge 1.20.1/1.21.1 собирается через Gradle wrapper (и CI-джобу `export-mod`),
  первая сборка требует сети и JDK 17/21. Экспорт асинхронный: снимок реестров снимается на
  серверном потоке, сериализация и атомарная запись идут в фоновом worker-потоке.
  Динамические рецепты, предметы, созданные в рантайме, и NBT-варианты в индекс не попадают.
- Версия Minecraft/загрузчика берётся только из `mmc-pack.json`; для обычной папки с модами
  загрузчик считается неизвестным. Forge-инстансы (`net.minecraftforge`) распознаются:
  `META-INF/mods.toml` классифицируется по загрузчику сборки (`neoforge.mods.toml` — всегда
  NeoForge; в Forge — Forge; в NeoForge 47.x/1.20.1 зависимость `forge` считается
  NeoForge-совместимой, а в NeoForge 20.2+/21.x мод только с зависимостью `forge` — это
  Forge-мод и даёт `loaderMismatch`; в Fabric-сборке голый `mods.toml` даёт NeoForge; при
  неизвестном загрузчике Forge определяет только зависимость `modId = "forge"`),
  `loaderMismatch` работает между Forge/NeoForge/Fabric, builtin `forge` в NeoForge-сборке
  алиас на версию `neoforge` только для 47.x (1.20.1), в 20.2+/21.x не проверяется.
  Quilt и мультизагрузочные jar не поддерживаются.
- Зависимости вложенных Jar-in-Jar/JarJar модов не проверяются; вложенность глубже 5 уровней
  и jar больше 128 МБ пропускаются; поле `side` зависимостей не учитывается.
- Эвристики повторов (`CATEGORIES`, jar-сигнатуры, Jaccard) дают `medium`/`low`, а
  curated-правила при совпадении по известным ID — `high`. Сигнатуры jar читают central
  directory и ключи `assets/*/lang/en_us.json` (до 64 ключей); `low` требует нескольких
  слабых сигналов, одиночный слабый отбрасывается. Эвристики не являются `Issue`.
- Кэш анализа в памяти MCP-сервера инвалидируется по метаданным входов (размер и mtime
  `mmc-pack.json`, jar-файлов, индекса, review/manual-файлов), а не по содержимому: правка
  файла с сохранением размера и mtime (восстановление из бэкапа, `cp -p`) или изменение
  только прав доступа могут не заметиться до следующей правки. Подробности —
  `docs/MCP.md`.
- Вердикты ИИ не кэшируются в app-cache: MCP-сервер сохраняет их в
  `fixpack-overlaps-review.json` рядом со сборкой (или в `config/fixpack/`), приложение
  перечитывает файл при открытии/обновлении. Ручные решения пользователя («одно и то же»,
  «не одно и то же», «совместимое дополнение», сброс) сохраняются в
  `config/fixpack/fixpack-overlaps-manual.json` с приоритетом над ИИ; в интерфейсе и отчёте
  они помечаются «Вы: …». Битые/некорректные записи в файле проверки пропускаются с
  предупреждением (лимит 16 МиБ, `schemaVersion <= 1`); существующий файл с битыми
  записями не перезаписывается инструментами. Ручные решения для `suggestedPairs` пока не
  поддерживаются.
- MCP-сервер запускается вручную из панели «Повторы» (кнопка «Запустить MCP») или
  MCP-клиентом пользователя; автозапуска при старте приложения и регистрации в
  сторонних MCP-клиентах нет. HTTP-режим — только локальный (`127.0.0.1`), без TLS и
  авторизации; `POST /mcp` требует `Content-Type: application/json` и отклоняет
  кросс-доменные запросы браузера (`Origin`/`Sec-Fetch-Site`). Для
  `cargo check/test -p fixpack` и бандла нужен staged sidecar
  (`scripts/stage-mcp-sidecar.sh`).

## Документация

- `docs/ARCHITECTURE.md` — слои, поток данных, кэш, ошибки, добавление правил и адаптеров.
- `docs/PLAN.md` — план этапов, открытые вопросы и статус MVP 1.
- `docs/INDEX_FORMAT.md` — формат `fixpack-index.json`.
- `docs/OVERLAP_REVIEW_FORMAT.md` — формат `fixpack-overlaps-review.json` и
  `fixpack-overlaps-manual.json`.
- `docs/MCP.md` — MCP-сервер `fixpack-mcp`, инструменты, протокол и HTTP-режим.
- `AGENTS.md` — соглашения по коду и границам слоёв.
