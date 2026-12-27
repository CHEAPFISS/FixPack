# Архитектура FixPack

Документ описывает фактическую структуру MVP 1: слои, направление зависимостей, поток данных
от выбора сборки до `PackAnalysis`, где считаются проблемы и эвристики повторов, как устроены
кэш, ошибки и синхронизация типов, и как добавлять правила/адаптеры.

## 1. Слои и правило зависимостей

Зависимости направлены только внутрь:

```
src/ (React + TS)  ──invoke──▶  src-tauri/  ──▶  application  ──▶  adapters  ──▶  domain
MCP client (ИИ)    ──stdio/HTTP──▶  crates/fixpack-mcp/  ──▶  application  ──▶  adapters  ──▶  domain
```

Фактически в Rust:

- `crates/fixpack-core/src/domain/` — чистые сущности и правила. Не импортирует `adapters`,
  `application`, Tauri, `serde_json`/`zip`/`toml` и не делает I/O. Serde-производные на
  выходных DTO допустимы, но без логики сериализации.
- `crates/fixpack-core/src/adapters/` — чтение/запись файлов и форматов, превращение их в
  доменные типы и типизированные ошибки адаптеров (`PackLoadError`, `JarError`,
  `IndexLoadError`, `ReviewError`). Бизнес-правил здесь нет.
- `crates/fixpack-core/src/application.rs` — сценарии (`load_and_analyze*`,
  `save_ai_verdict*`/`clear_ai_verdict*`/`save_ai_suggested_pair*`/
  `remove_ai_suggested_pair*` в вариантах `*_with_options` и `*_with_analysis`,
  `save_overlap_decision*`) и маппинг ошибок адаптеров в `ImportError`. Варианты
  `*_with_analysis` применяют review к переданному `PackAnalysis` через
  `reapply_review` без повторного чтения jar/индекса. Оркестрация без собственных правил
  анализа.
- `crates/fixpack-mcp/src/` — транспортная оболочка MCP: JSON-RPC 2.0 диспетчер,
  инструменты, stdio и запасной HTTP-транспорт, а также кэш последнего `PackAnalysis` по
  отпечатку входов из `fixpack-core`. Вызывает только сценарии `fixpack-core`
  (`LoadOptions` + `cache_dir`), логики анализа не содержит.
- `src-tauri/src/lib.rs` — тонкая оболочка: Tauri-команды, путь к app-cache, регистрация
  плагина диалогов и state `McpState`. Логики анализа и разбора файлов здесь нет.
- `src-tauri/src/mcp.rs` — управление процессом `fixpack-mcp` (тонкая композиция):
  выбор свободного локального порта, запуск sidecar в HTTP-режиме с `--pack`/`--index`/
  `--cache-dir`, статус, остановка и гарантированное завершение при выходе; поиск
  бинарника (`FIXPACK_MCP_BIN`, рядом с exe, `target/debug`). Логики MCP-инструментов
  или анализа здесь нет.
- `src/` — React/TypeScript. Не знает о Rust-модулях, работает только с JSON-типами из
  `src/lib/types.ts`; все `invoke` и нативные диалоги находятся в `src/lib/ipc.ts`.

## 2. Карта модулей ядра

| Модуль | Назначение |
| --- | --- |
| `domain/version.rs` | `VersionRange` и сравнение версий: Maven-диапазоны/`ComparableVersion` для NeoForge, Fabric-предикаты (`>=`, `<`, `^`, `~`, `x`-wildcard, `||`, `!=`), объединения диапазонов. |
| `domain/metadata.rs` | `LoaderKind`, `DependencyKind`, `Dependency`, `JarFingerprint`, `ModDescriptor`. |
| `domain/pack.rs` | `PackInfo`, `PackMod`, `BundledMod`, `FailedModFile`, `LoadedPack`, `PackFormat`. |
| `domain/issue.rs` | `Issue`, `IssueKind`, `Severity` — только жёсткие находки анализа, не эвристики. |
| `domain/analysis.rs` | `analyze`/`analyze_with_items`: строит `ModNode`, `ModEdge`, статусы и `Issue`, вызывает `items::analyze_items`; результат — `PackAnalysis`. |
| `domain/items.rs` | `ItemIndex`, `ItemIndexInput`, `ItemIndexView`; дубли предметов/рецептов, правила `CATEGORIES`, jar-пересечения, IDF-взвешенный Jaccard (`IndexSimilarity`). |
| `domain/overlap_review.rs` | `ReviewVerdict`, `AiVerdict`, `OverlapReview`, `SuggestedOverlap`, `apply_review`: привязка вердиктов ИИ к кандидатам и разбор `suggestedPairs`. |
| `adapters/pack.rs` | Детект формата (инстанс Prism/MultiMC, папка `mods`, папка с jar), чтение `mmc-pack.json`, сортированный обход jar, подъём модов из jar-обёрток. |
| `adapters/jar.rs` | Чтение zip, выбор парсера по загрузчику/метаданным, Jar-in-Jar/JarJar с рекурсией до 5 уровней, `jar_fingerprint` по central directory, кэш метаданных `<cache_dir>/jars/<sha1>-<loader>.json`. |
| `adapters/fabric.rs`, `adapters/neoforge.rs` | Парсеры `fabric.mod.json` и `META-INF/(neoforge.)mods.toml`. |
| `adapters/index.rs` | Поиск `fixpack-index.json`, проверка размера/схемы, нормализация записей, кэш разобранного индекса по SHA-1. |
| `adapters/review.rs` | Чтение/запись `fixpack-overlaps-review.json` и `fixpack-overlaps-manual.json` (лимит 16 МиБ, `schemaVersion <= 1`, атомарная запись); поиск файлов рядом с инстанцией/сборкой. |
| `adapters/fingerprint.rs` | Дешёвый SHA-1-отпечаток входов анализа (`analysis_input_fingerprint`): пути/метаданные `mmc-pack.json`, jar-файлов в папке модов, найденного/явного индекса и review/manual-файлов (только размер и mtime, без чтения содержимого). |
| `adapters/sha1.rs` | Собственный потоковый SHA-1 (`Sha1::update`/`finish_hex`, `sha1_hex`) для ключей кэша (не для безопасности); новых зависимостей не требует. |
| `application.rs` | `LoadOptions { index_path, cache_dir }`, `ImportError`; сценарии загрузки/анализа, сохранения/очистки AI-вердиктов и предложенных пар, ручных решений. |
| `crates/fixpack-mcp` | MCP-сервер: JSON-RPC `initialize`/`ping`/`tools/list`/`tools/call`, 11 инструментов, stdio и HTTP-транспорт (`POST /mcp`, `GET /health`); кэш `PackAnalysis` с инвалидацией по `analysis_input_fingerprint`, отдельные блокировки состояния и тяжёлой работы, single-flight анализ. |
| `src-tauri/src/mcp.rs` | Управление дочерним процессом `fixpack-mcp` из UI: подбор свободного порта, `--http`/`--pack`/`--index`/`--cache-dir`, статус, остановка при выходе. |

## 3. Поток данных: от выбора сборки до `PackAnalysis`

1. **UI.** `src/App.tsx` вызывает `pickPackDirectory`/`pickIndexFile` и `analyzePack` из
   `src/lib/ipc.ts`. `analyzePack(path, indexPath?)` делает `invoke("analyze_pack", { path,
   indexPath })`.
2. **Tauri.** `analyze_pack` в `src-tauri/src/lib.rs` вычисляет `fixpack_cache_dir(app) =
   <app_cache_dir>/fixpack` и вызывает
   `fixpack_core::load_and_analyze_with_options(path, LoadOptions { index_path, cache_dir })`,
   превращая `ImportError` в строку для JS.
3. **Загрузка сборки.** `pack::load_pack` определяет формат:
   - `mmc-pack.json` + `minecraft/mods` → `PackFormat::Instance`, версии/загрузчик из
     `components` (`net.minecraft`, `net.neoforged`, `net.fabricmc.fabric-loader`);
   - папка с `mods/` или папка с jar-файлами → `PackFormat::ModsDirectory`,
     `LoaderKind::Unknown`;
   - файл архива → `PackLoadError::Unsupported` с сообщением про следующий этап.

   Jar-файлы обходятся в отсортированном по имени порядке. `jar::read_jar` читает метаданные
   верхнего jar и рекурсивно вложенные jar-ы; при заданном `cache_dir` результат берётся из
   `<cache_dir>/jars/<sha1>-<loader>.json` или кэшируется после разбора. Если у jar нет
   собственных метаданных (обёртки `*-all.jar`, `*-standalone.jar`), его вложенные моды
   поднимаются до обычных `PackMod`. Неопознанные/нечитаемые jar не валят импорт — попадают
   в `LoadedPack.failed` и не кэшируются.
4. **Индекс.** `application` выбирает путь: явный `LoadOptions.index_path` или
   `index::find_index_file` (корень инстанса, `minecraft/`, `config/fixpack/`, для папки
   `mods` — рядом с ней). `index::load_index_with_cache` проверяет размер (≤ 128 МиБ), читает
   файл, ищет кэш по SHA-1 содержимого и парсит/нормализует `parse_index`, если кэша нет.
   Ошибка индекса не прерывает импорт: она сохраняется в `error`/`error_kind`, а для
   несовпадения версии Minecraft/загрузчика формируется `version_warning`.
5. **Анализ.** `analysis::analyze_with_items(&loaded, ItemIndexInput { ... })`:
   - создаёт `ModNode` (`key = "<fileName>#<index>"`, стабилен при одинаковом наборе файлов);
   - проверяет зависимости: встроенные цели (`minecraft`, `neoforge`/`forge`,
     `fabricloader`, `java`) сверяются с версией инстанса, обычные — с найденными модами,
     вложенные Jar-in-Jar/JarJar — с провайдерами из `LoadedPack.bundled`; для конфликтных
     рёбер строит `ModEdge`, для проблем — `Issue`;
   - добавляет находки по дублям `modId`, несовпадению загрузчика и `failed`-jar-ам;
   - вызывает `items::analyze_items(index_input, &mods)` для `ItemIndexView`;
   - возвращает `PackAnalysis { pack, mods, edges, issues, summary, items }`.
6. **ИИ-вердикты и ручные решения (опционально).** `find_review_file` ищет
   `fixpack-overlaps-review.json` рядом с инстанцией/сборкой (корень, `minecraft/`,
   `config/fixpack/`, для папки `mods` — рядом с ней); отсутствующий файл игнорируется,
   нечитаемый/невалидный даёт предупреждение в `review_warnings`. Затем
   `overlap_review::apply_review(&mut analysis.items, &analysis.mods, &review)` проставляет
   `ai`-вердикты кандидатам, добавляет `suggested_overlaps` и `review_warnings`. После
   этого `find_manual_decisions_file` + `load_manual_decisions` + `apply_manual_decisions`
   накладывают решения пользователя (`source: user`, перекрывают ИИ; ошибка чтения даёт
   предупреждение). Записывают файлы только сценарии `save_ai_*` (через MCP-сервер) и
   `save_overlap_decision*` (UI); сценарии проверяют существование кандидата/модов,
   обоснования и формат ID, адаптер нормализует ID и пишет атомарно.
7. **UI.** `App.tsx` хранит `PackAnalysis`, переключает вкладки и выбранный мод; кнопка
   «Обновить» повторяет `analyzePack` для текущей сборки и подхватывает свежие вердикты.
   Вкладка «Повторы» получает `functionalOverlaps`, `indexSimilarities`,
   `suggestedOverlaps`, `reviewWarnings`; «Предметы» — `items`; отчёт строится в
   `src/lib/report.ts` из того же `PackAnalysis`.

## 4. Где считаются проблемы и эвристики

- **`Issue` (жёсткие находки).** Только `domain/analysis.rs` через `IssueKind`:
  `missingDependency`, `versionMismatch`, `incompatible`, `discouraged`, `duplicateModId`,
  `loaderMismatch`, `unidentifiedJar`, `unreadableJar`. Они влияют на `ModStatus` и
  `Summary.errorsCount`/`warningsCount`.
- **`domain/items.rs::analyze_items`.** Всегда считает правила и jar-пересечения (даже без
  индекса, с `available: false`). С индексом дополнительно:
  - `find_duplicate_items`: нормализованное имя (пробелы/регистр), имя, совпадающее с `id`,
    пропускается; группа показывается при ≥2 уникальных предметах из ≥2 модов;
  - `find_duplicate_recipes`: сигнатура `type|отсортированные outputs|отсортированные
    ingredients`; нужны выходы и ингредиенты, ≥2 рецепта из ≥2 модов; совпадения внутри
    одного мода считаются вариантами;
  - `find_functional_overlaps`: правила `CATEGORIES` (`known_ids` точно по `modId`,
    `keywords` целыми токенами в `modId` + отображаемом имени; описания не читаются;
    аддоны `<known_id>_*` и библиотеки/API по `LIBRARY_IDS` и суффиксам
    `lib`/`library`/`api`/`core` пропускаются). `high` — только если категория `curated` и
    все участники совпали по `known_ids`, иначе `medium`. В конец списка добавляются
    `find_jar_overlaps`: уникальные не-библиотечные моды сравниваются по `JarFingerprint`
    (пакеты, рецепты, mixin-конфиги, пространства ресурсов, lang-ключи). Сильные совпадения
    (общие пакеты ≥2, либо ≥1 пакет и вместе с этим ≥2 общих имён рецептов / mixin-конфиг /
    общее пространство ресурсов) дают `medium`; при ≥2 слабых сигналах (включая ≥2 общих
    lang-ключа) — `low`. Результат — `FunctionalOverlap` с категорией `jar:<modA>:<modB>`,
    до 50 пар, сортировка по уверенности и силе сигналов; в `reason` выводятся общие
    lang-ключи;
  - `find_index_similarities`: только моды сборки без библиотек/`minecraft`; по предметам
    строятся теги (без `#`), токены `id`-пути и слова имени, по рецептам — токены
    `type:`, `out:`, `tag:`, `item:`. Для каждого сигнала считается IDF-подобный вес
    (`0.25 + ln((n_eff + 1) / (df + 1))`, `n_eff = max(число модов, 8)`) и взвешенный
    Jaccard. Сильный сигнал проходит при достаточном числе общих токенов (теги ≥2,
    предметы ≥3, рецепты ≥3) и Jaccard ≥ 0.30 — одна сильная сигнатура даёт `medium`
    (score = максимум сильных сигналов). Слабые пороги (теги ≥1, предметы ≥2, рецепты ≥2,
    Jaccard ≥ 0.15) требуют ≥2 сигналов с суммарным score ≥ 0.30 — это `low`
    (score = сумма слабых сигналов, < 1); одиночный слабый сигнал отбрасывается. Пары
    сортируются по score и обрезаются до 50; `ai: None`.
- **`domain/overlap_review.rs::apply_review`.** Для `reviews` разбирает `candidateId`:
  `rule:<category>` ищет `FunctionalOverlap` с такой категорией (включая `jar:<a>:<b>`),
  `index:<a>:<b>` — пару `IndexSimilarity` без учёта порядка; неизвестные ID не ломают
  импорт, а суммируются в предупреждение, к которому добавляются предупреждения парсера
  (`review.warnings`). `suggestedPairs` проверяют два разных мода из сборки (по `modId`),
  пропускают `verdict = different`, дедуплицируют и сортируют. Результат сохраняется в
  `view.suggested_overlaps` и `view.review_warnings`.

## 5. Кэши и обмен файлами

- **Кэш индекса.** `adapters/index.rs::load_index_with_cache(path, cache_dir)`:
  - лимит файла 128 МиБ (`MAX_INDEX_SIZE`), BOM снимается, `schemaVersion` обязателен;
    версия больше `1` — `IndexLoadError::UnsupportedVersion`;
  - ключ кэша — `sha1_hex(bytes)` в `adapters/sha1.rs`; файл
    `<cache_dir>/index/<sha1>.json` содержит `CachedIndex { cacheVersion: 1, index }`;
  - кэш используется, только если `cacheVersion == 1` и
    `index.formatVersion == Some(1)`; иначе индекс парсится заново;
  - запись кэша — через временный `*.json.tmp` и `rename`, ошибки чтения/записи/создания
    директории игнорируются и не влияют на результат анализа.
- **Кэш метаданных jar.** `adapters/jar.rs::read_jar(path, preferred_loader, cache_dir)`
  сначала хеширует файл потоковым `Sha1` (без чтения целиком в память), затем ищет
  `<cache_dir>/jars/<sha1>-<loader>.json` (`loader`: `fabric`/`neoforge`/`default`,
  `cacheVersion: 2`; версия 1 без lang-ключей пересчитывается). Кэшируется `JarContents`
  (верхние и вложенные моды, зависимости,
  `provides`, `JarFingerprint` с `langKeys`); диапазоны версий восстанавливаются из `rangeText` по
  загрузчику дескриптора. Кэш успешного чтения пишется атомарно; битый/устаревший файл
  кэша игнорируется, ошибки записи не ломают загрузку, ошибки чтения jar не кэшируются.
- **Общие пути.** Tauri передаёт `<app_cache_dir>/fixpack` в `LoadOptions.cache_dir`
  (`fixpack_cache_dir`); `load_and_analyze(path)` без опций кэш не использует.
- **Кэш анализа в MCP.** `McpServer` хранит последний `Arc<PackAnalysis>` и перед
  использованием сверяет `analysis_input_fingerprint` с путём индекса из `resolve_index_file` (дешёвые метаданные
  файлов). Read-only инструменты при совпадении отпечатка отвечают из кэша; сохранение
  вердиктов/пар выполняется под `work`-мьютексом против закэшированного анализа (через
  `*_with_analysis`, без повторного чтения jar/индекса) и сразу обновляет кэш новым
  отпечатком. Блокировка
  состояния не удерживается во время анализа/записи, поэтому `ping`, `tools/list`,
  `initialize` и ошибки неизвестных методов не ждут тяжёлый вызов; `--pack` в CLI только
  проверяет пути и прогревается лениво при первом инструменте.
- **Хранение вердиктов ИИ.** MCP-сервер (`crates/fixpack-mcp`) вызывает сценарии
  `save_ai_verdicts_with_analysis`/`clear_ai_verdict_with_analysis`/
  `save_ai_suggested_pair_with_analysis`/`remove_ai_suggested_pair_with_analysis` из
  `application.rs`. Они валидируют `candidateId` по текущему анализу
  (`candidate_exists`), `modId` для `suggestedPairs` (два разных существующих мода, пары
  нет среди кандидатов), запрещают `different` в `suggestedPairs` и пустое обоснование.
  `adapters/review.rs::save_ai_verdicts` (пакет, одна запись)/`save_suggested_pair`/
  `save_manual_decision` нормализуют `rule:`/`index:`-ID (включая сортировку модов),
  проверяют формат/лимиты, заменяют запись с тем же ID/парой, сортируют список и пишут
  `fixpack-overlaps-review.json` атомарно (`.json.tmp` + rename): существующий файл
  выбирается `find_review_file`, иначе — `config/fixpack/fixpack-overlaps-review.json`
  (для папки `mods` — в `config/fixpack/` рядом с ней). Файл с битыми записями не
  перезаписывается — возвращается `ReviewError::Parse`/`InvalidEntry` (`isError: true` в
  MCP). `parse_review` требует `schemaVersion` (≤ 1), `reviews`/`suggestedPairs` при
  `null` считаются пустыми; невалидные записи пропускаются в `OverlapReview.warnings`,
  затем в `review_warnings`; лимит файла — 16 МиБ.
- **Ручные решения.** `adapters/review.rs::save_manual_decision` пишет
  `fixpack-overlaps-manual.json` (существующий файл или `config/fixpack/…`; атомарно,
  `suggestedPairs` не читаются/не пишутся; битый файл не перезаписывается). Применяются
  после ИИ и перекрывают его. В MCP `rejectedByAi`/`overriddenByUser` различают источник
  вердикта (`ai` или `user`). Формат — `docs/OVERLAP_REVIEW_FORMAT.md`; запуск и
  инструменты MCP — `docs/MCP.md`.

## 6. Ошибки

- `PackLoadError { NotFound, Unsupported, Io }` → `ImportError` с русскими сообщениями;
  отсутствующий путь/неподдерживаемый формат прерывают импорт.
- `JarError { Unreadable, Unidentified }` не прерывает импорт: файл попадает в
  `LoadedPack.failed` и затем в `Issue` (`unreadableJar`/`unidentifiedJar`).
- `IndexLoadError { Io, Parse, UnsupportedVersion }` не прерывает импорт: сохраняется в
  `ItemIndexView.error`/`error_kind` (`io`/`parse`/`unsupportedVersion`), вкладка
  «Предметы» показывает состояние ошибки, остальной анализ работает.
- `ReviewError { Io, Parse, UnsupportedVersion, InvalidDecision, InvalidEntry, Write }` в
  `application` превращается в `ImportError::Review` (AI-сценарии MCP) или
  `ImportError::Manual` (ручные решения UI). Для автоматически найденного файла вердиктов
  ошибка игнорируется, для ручного файла — даёт предупреждение в `review_warnings`.
  Неизвестные кандидаты/пары и дубли в `suggestedPairs` дают предупреждения в UI/отчёте.
  MCP-сервер оборачивает ошибки сценариев в `tools/call` с `isError: true` и русским
  текстом, не прерывая сервер.
- В UI ошибки команд приходят строками (`Result<T, String>` в Tauri), показываются баннером
  или в `Welcome`.

## 7. Сериализация и синхронизация с TypeScript

- Все выходные структуры ядра используют `#[serde(rename_all = "camelCase")]`; enum-значения,
  где это важно, — `lowercase` или `snake_case` (`ReviewVerdict`).
- `src/lib/types.ts` — ручное зеркало JSON-контракта `PackAnalysis`. При добавлении/
  переименовании поля или enum-варианта в Rust нужно обновить `types.ts` (и места
  использования в UI/отчёте) в том же изменении. `ModNode.fingerprint` помечен
  `#[serde(skip)]` и в JSON/TS не попадает.
- `src/lib/report.ts::buildReport` строит Markdown и JSON из `PackAnalysis`; для JSON
  полностью очищаются массивы `items.items` и `items.recipes` (могут быть мегабайтами),
  остальные разделы и счётчики сохраняются.
- Внешние форматы описаны отдельно: `docs/INDEX_FORMAT.md` (индекс),
  `docs/OVERLAP_REVIEW_FORMAT.md` (хранение вердиктов/ручных решений) и `docs/MCP.md`
  (MCP-сервер и инструменты). При изменении адаптеров или MCP синхронизируйте эти
  документы.

## 8. Как расширять

### Добавить категорию/правило повторов

1. Новая категория — добавьте запись в `CATEGORIES` в `domain/items.rs`: `id`, `label`,
   `curated` (даёт ли `high` при полном совпадении по `known_ids`), `known_ids`, `keywords`,
   `reason`. UI и отчёт подхватят её автоматически (категория и уверенность уже в контракте).
2. Отдельная эвристика — чистая функция, возвращающая `FunctionalOverlap`/`IndexSimilarity`
   (или новый DTO), вызываемая из `find_functional_overlaps`/`analyze_items`. Соблюдайте
   правила: библиотеки и аддоны не считать самостоятельными функциями, описания в правилах не
   читать, эвристики не превращать в `Issue`.
3. Если добавляете новые поля в сериализуемые типы — обновите `src/lib/types.ts`,
   `src/lib/report.ts`, `OverlapsTab.tsx` (и при необходимости `docs/OVERLAP_REVIEW_FORMAT.md`).
   Для нового вида кандидата ИИ расширьте `canonical_candidate_id`/`candidate_exists`/
   `find_verdict`/`attach_entries` в `overlap_review.rs` и описания/валидацию инструментов
   в `crates/fixpack-mcp`.

### Добавить адаптер/источник данных

1. Создайте модуль в `crates/fixpack-core/src/adapters/` с типизированной ошибкой (`enum ...
   Error`) и функциями, возвращающими доменные типы. Не кладите правила анализа в адаптер и
   не импортируйте Tauri.
2. Зарегистрируйте модуль в `adapters/mod.rs`, добавьте сценарий/маппинг ошибок в
   `application.rs` (и реэкспорт в `src/lib.rs` при необходимости).
3. Если нужен IPC: тонкая команда в `src-tauri/src/lib.rs` (пути/кэш передаются
   параметрами из Tauri, анализ — в ядре), обёртка `invoke`/диалог в `src/lib/ipc.ts` и
   синхронные типы в `src/lib/types.ts`.
4. Добавьте unit-тесты в модуль и интеграционный тест в `crates/fixpack-core/tests/` на
   временных фикстурах (`tempfile`); для MCP — тест в `crates/fixpack-mcp/tests/mcp.rs`.
   Проверьте `cargo fmt --all -- --check`, `cargo test -p fixpack-core`,
   `cargo test -p fixpack-mcp`, `bash scripts/stage-mcp-sidecar.sh debug`,
   `cargo check -p fixpack`, `cargo check -p fixpack-mcp`, `pnpm build`.

### Ограничения архитектуры

- Не добавляйте зависимости без согласования; SHA-1 для кэша уже свой, для JSON/zip/toml
  используются существующие crate-ы; `fixpack-mcp` обходится `serde_json` и std (HTTP на
  `TcpListener`).
- Домен не должен знать о файлах и Tauri; фронтенд — о Rust-модулях и прямых `invoke`;
  `fixpack-mcp` — только транспорт, кэш анализа и вызовы сценариев ядра.
- Лимиты и атомарность записи (128 МиБ индекс, 16 МиБ review, временный файл + rename для
  кэша) сохраняйте при изменении адаптеров.
