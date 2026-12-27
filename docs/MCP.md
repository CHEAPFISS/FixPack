# MCP-сервер `fixpack-mcp`

FixPack не вызывает ИИ и не хранит API-ключи. Проверку повторов функционала выполняет
внешний ИИ-агент, подключённый к MCP-серверу `fixpack-mcp`: он читает сборку и кандидатов,
вызывает инструменты поиска по индексу предметов/рецептов, сохраняет вердикты и
предлагает пары модов, которых не было среди кандидатов.

Сервер — отдельный бинарник в `crates/fixpack-mcp`, зависит только от `fixpack-core` и
`serde_json`. Основной транспорт — stdio (JSON-RPC 2.0, по одному сообщению в строке),
запасной — HTTP (`--http`; сервер также запускается из UI FixPack).

## Запуск

```bash
cargo build --release -p fixpack-mcp
target/release/fixpack-mcp --help
```

Для реальной работы и замеров используйте release-бинарь: debug-профиль в `Cargo.toml`
оптимизирован лишь частично (`opt-level = 1`, зависимости — `2`) ради быстрой
пересборки, поэтому холодный анализ сборки в нём заметно дольше. Debug-бинарник
удобен для разработки и запускается из dev-режима Tauri.

Флаги:

| Флаг | Описание |
| --- | --- |
| `--pack <path>` | Открыть инстанс Prism/MultiMC, папку сборки, папку `mods` или папку с jar при старте. Проверяется только путь; анализ выполняется лениво при первом инструменте, поэтому `initialize`/`ping`/`tools/list` и HTTP `/health` отвечают сразу. Иначе агент вызывает инструмент `open_pack`. |
| `--index <path>` | Явный `fixpack-index.json` вместе с `--pack`. |
| `--cache-dir <dir>` | Корень кэша FixPack (индекс и метаданные jar). По умолчанию `$XDG_CACHE_HOME/fixpack` или `~/.cache/fixpack`. |
| `--http [addr]` | Запасной HTTP-транспорт; адрес по умолчанию `127.0.0.1:7147`. |
| `-h`, `--help` | Справка. |

Пример конфигурации MCP-клиента (stdio):

```json
{
  "mcpServers": {
    "fixpack": {
      "command": "/path/to/fixpack-mcp",
      "args": ["--pack", "/path/to/instance"]
    }
  }
}
```

Без `--pack` агент сначала вызывает `open_pack` с путём к сборке. Индекс подхватывается
автоматически рядом с инстансом/сборкой (корень, `minecraft/`, `config/fixpack/`, для
папки `mods` — рядом с ней) или передаётся через `--index`/`indexPath`.

### Запуск из UI FixPack

На вкладке «Повторы» есть панель «MCP-сервер для ИИ-агента»:

- **«Запустить MCP»** запускает sidecar-бинарник `fixpack-mcp` в HTTP-режиме на
  `127.0.0.1:7147` (или следующем свободном порту) с текущей сборкой, выбранным вручную
  индексом (если есть) и app-cache в `--cache-dir`. Кнопка «Остановить» завершает процесс;
  сервер также останавливается при выходе из приложения. Автозапуска при старте FixPack
  нет — запуск только вручную.
- Если после запуска открыть другую сборку или выбрать другой индекс, панель покажет
  предупреждение и предложит «Перезапустить» сервер с новыми параметрами.
- **«Скопировать stdio-конфиг»** копирует готовый JSON для MCP-клиента (путь к бинарнику,
  `--pack`/`--index` текущей сборки и `--cache-dir`).
- Статус сервера опрашивается, пока вкладка открыта; после сохранения вердиктов агентом
  нажмите «Обновить» в шапке FixPack.

Бинарник ищется так: переменная `FIXPACK_MCP_BIN`, затем `fixpack-mcp` рядом с
исполняемым файлом приложения (sidecar в бандле), затем `target/debug/fixpack-mcp` в
dev-режиме. Перед `cargo check -p fixpack` / `cargo test -p fixpack` и для бандла нужен
staged-бинарник `src-tauri/binaries/fixpack-mcp-<target-triple>`: его готовит
`bash scripts/stage-mcp-sidecar.sh [debug|release]` (это же делают `beforeDevCommand` и
`beforeBuildCommand` в `src-tauri/tauri.conf.json`).

## Протокол

- `initialize` — возвращает `protocolVersion` из поддерживаемых (`2025-03-26`,
  `2024-11-05`; для неподдерживаемой версии клиента — `2025-03-26`),
  `capabilities.tools`, `serverInfo` и `instructions` с описанием сценария.
- `notifications/initialized` и другие уведомления без `id` игнорируются.
- `ping` → `{}`.
- `tools/list` → список инструментов со схемами аргументов.
- `tools/call` → `{ "content": [{ "type": "text", "text": "<JSON>" }] }`; текст ответа —
  компактный JSON без отступов и переводов строк (`serde_json::to_string`). Ошибки
  валидации/выполнения возвращаются как `isError: true` с русским текстом, ошибки
  JSON-RPC — коды `-32700` (parse), `-32600` (invalid request), `-32601` (unknown
  method), `-32602` (invalid params/unknown tool), `-32603` (internal).

## Инструменты

| Инструмент | Аргументы | Назначение |
| --- | --- | --- |
| `open_pack` | `path`, `indexPath?` | Открыть сборку и вернуть обзор. |
| `get_pack_overview` | `issueLimit?` (0–20, по умолчанию 5) | Метаданные сборки, сводка, счётчики проблем (`issues.total`, `bySeverity`, `byKind`) и первые `issueLimit` проблем в `issues.top`, статус индекса, счётчики повторов/дублей и предупреждения проверки. Полный список проблем — через `list_issues`. |
| `list_issues` | `severity?`, `kind?`, `modId?`, `limit?` (20, до 200), `offset?` | Проблемы анализа с фильтрами по важности (`error`/`warning`), типу (`missingDependency`, `versionMismatch`, `incompatible`, `discouraged`, `duplicateModId`, `loaderMismatch`, `unidentifiedJar`, `unreadableJar`), моду и пагинацией. |
| `list_mods` | `query?`, `limit?` (50, до 200), `offset?` | Краткий список модов: массивы по `fields` = `modId`, `name`, `version`, `status`, `dependencies` (число зависимостей); фильтр `query` по `modId`/названию/описанию. Полный мод — `get_mod`. |
| `get_mod` | `modId` | Мод по `modId` или ключу узла: метаданные, зависимости, связанные проблемы. |
| `list_overlap_candidates` | `source?` (`all`/`rule`/`index`), `decision?` (`all`/`unresolved`/`resolved`), `modId?`, `limit?` (20, до 200), `offset?` | Краткие кандидаты `candidates`: `candidateId` (`rule:<category>` / `index:<a>:<b>`), `confidence`, `mods` (список modId), `verdict`, `verdictSource`, для `index` — `score`; `decision` фильтрует по наличию вердикта. `suggestedPairs` возвращаются только при `source=all` и `decision` не `unresolved` (у предложенной пары всегда есть вердикт). Причины, метка категории и сигналы — через `get_overlap_candidate`. |
| `get_overlap_candidate` | `candidateId` | Детали одного кандидата: причина, общие сигналы (`sharedTags`, `sharedItemTokens`, `sharedRecipeTokens`), полный вердикт, `rejectedByAi`, `overriddenByUser`. Поддерживает `rule:…`, `index:…` и `suggested:<a>:<b>`. |
| `set_overlap_verdict` | `candidateId`, `verdict`, `reason`, `confidence?`, `category?` | Сохранить/заменить вердикт ИИ для существующего кандидата. |
| `set_overlap_verdicts` | `verdicts: [{ candidateId, verdict, reason, confidence?, category? }]` (1–200) | Пакетно сохранить вердикты за одну атомарную запись файла и без повторного анализа сборки. Повторяющиеся кандидаты в пакете отклоняются до записи. |
| `clear_overlap_verdict` | `candidateId` | Удалить сохранённый вердикт ИИ кандидата. |
| `suggest_overlap_pair` | `mods: [a, b]`, `verdict`, `reason`, `confidence?`, `category?` | Предложить пару двух разных существующих модов, которой нет среди кандидатов. |
| `remove_suggested_pair` | `mods: [a, b]` | Удалить ранее предложенную пару (порядок модов не важен). |
| `search_items` | `query?`, `modId?`, `tag?`, `creativeTab?`, `limit?` (20, до 200), `offset?` | Поиск предметов в загруженном индексе; `query` ищет по `id`/названию/тегу/`creativeTab`, `creativeTab` — точный фильтр по творческой вкладке. Предметы отдаются краткими полями `id`, `name`, `modId`, `tags`, `creativeTab?`, с пагинацией `limit`/`offset`. |
| `get_item_recipes` | `itemId`, `limit?` (20, до 200) | Рецепты, где предмет — выход (`asOutput`) или ингредиент (`asIngredient`); рецепты краткие: `id`, `recipeType`, `outputs: [{ item, count }]`, `ingredients`. |

В `tools/list` инструменты размечены MCP-аннотациями `readOnlyHint`/`destructiveHint`:
чтение сборки помечено `readOnlyHint: true`, изменение файла вердиктов
(`set_overlap_verdict`, `set_overlap_verdicts`, `clear_overlap_verdict`,
`suggest_overlap_pair`, `remove_suggested_pair`) — `destructiveHint: true`.

Вердикты: `same_function` (одно и то же), `different` (не одно и то же),
`compatible_addition` (совместимое дополнение). `confidence`: `high`, `medium` или `low`.
Для `suggest_overlap_pair` допустимы только `same_function` и `compatible_addition`.

Проверки при сохранении:

- `candidateId` должен существовать в текущем анализе (`rule:…` или `index:…` в любом
  порядке модов, регистр modId в `index:`-ID не важен); `index:`-ID нормализуется к
  отсортированному виду и возвращается в ответах в канонической форме.
- `mods` в `suggest_overlap_pair`/`remove_suggested_pair` — ровно два разных непустых
  `modId`; для предложения оба мода должны быть в сборке.
- `reason` обязателен и не может быть пустым.
- Пара, уже найденная среди кандидатов (правило или `indexSimilarities`), через
  `suggest_overlap_pair` отклоняется — для неё нужен `set_overlap_verdict`.
- Ответ `set_overlap_verdict`/`clear_overlap_verdict` содержит `effective` — итоговый
  вердикт с учётом приоритета ручных решений (`source: "ai"` или `"user"`) и
  `overriddenByUser`. `set_overlap_verdicts` возвращает `saved` и `results` (по одному
  `effective`/`overriddenByUser` на кандидата) в каноническом виде `candidateId`; пакет
  валидируется целиком до записи, при ошибке файл не меняется. Ручные решения
  пользователя из UI сервер не перезаписывает.
- `search_items`/`get_item_recipes` без загруженного индекса возвращают ошибку с
  объяснением; ошибки самого индекса не ломают открытие сборки и видны в обзоре.

## Хранение вердиктов

Инструменты сохраняют данные в `fixpack-overlaps-review.json` рядом со сборкой
(формат — `docs/OVERLAP_REVIEW_FORMAT.md`):

- существующий файл ищется в корне инстанса/сборки, `minecraft/`, `config/fixpack/`,
  `minecraft/config/fixpack/` (для папки `mods` — рядом с ней и в `config/fixpack/`
  рядом);
- если файла нет, создаётся `config/fixpack/fixpack-overlaps-review.json` (для папки
  `mods` — в `config/fixpack/` рядом с ней);
- запись атомарная (временный `.json.tmp` + rename); существующий файл с битыми
  записями не перезаписывается — инструмент возвращает ошибку;
- вердикты и предложенные пары сортируются по ID/модам, `schemaVersion: 1`.

После работы агента нажмите «Обновить» в шапке FixPack (или откройте сборку заново):
анализ перечитает файл и покажет вердикты, скрывая `different` фильтром «Показать
отклонённые ИИ». Предложенные пары появятся в блоке «Предложено ИИ». Ручные решения
пользователя (`config/fixpack/fixpack-overlaps-manual.json`) имеют приоритет над ИИ.

## Кэш анализа и производительность

`McpServer` хранит в памяти результат последнего `PackAnalysis` и переиспользует его между
вызовами инструментов. Перед использованием кэша вычисляется отпечаток входов
(`analysis_input_fingerprint` в `fixpack-core`): путь сборки, путь и метаданные
`mmc-pack.json`, список jar-файлов в папке модов (имя, размер, mtime), найденный или явно
заданный `fixpack-index.json`, а также файлы `fixpack-overlaps-review.json` и
`fixpack-overlaps-manual.json`. Содержимое jar и индекса не читается — только метаданные,
поэтому проверка кэша дешёвая.

- Если отпечаток совпал, read-only инструменты отвечают из кэша без повторного чтения jar
  и индекса.
- Если входы изменились снаружи (пользователь поменял ручные решения, правил
  `fixpack-overlaps-review.json` другой программой или появился индекс), анализ
  перевыполняется.
- Сохранение/очистка вердиктов и предложенных пар (`set_overlap_verdict`,
  `set_overlap_verdicts`, `clear_overlap_verdict`, `suggest_overlap_pair`,
  `remove_suggested_pair`) выполняются под отдельной очередью работы против уже
  закэшированного `PackAnalysis`: вердикт применяется к копии анализа через
  `apply_review`/`reapply_review` (ручные решения сохраняются), файл пишется один раз на
  пакет, а результат сразу обновляет кэш с новым отпечатком. Повторного чтения jar и
  индекса при тёплом кэше нет; полный анализ выполняется только при холодном кэше.
  Одновременно идущие тяжёлые вызовы не выполняют анализ дважды.
- `open_pack` при ошибке не меняет уже открытую сборку. `initialize`, `ping`,
  `tools/list` и ошибки неизвестного инструмента/метода не ждут анализа и не блокируются
  на время тяжёлого вызова.
- Состояние и кэш общие для stdio и всех HTTP-соединений; `serve_http` принимает
  `Arc<McpServer>`.

Ограничения кэша: отпечаток использует только метаданные (`len`, `mtime`) и не читает
содержимое файлов. Если файл изменён с сохранением размера и времени модификации
(например, `cp -p` или восстановление mtime из бэкапа), изменение может не заметиться до
следующей правки; изменение только прав доступа/читаемости тоже не меняет отпечаток.
Внутри процесса мутация вердикта сразу обновляет кэш; внешние изменения подхватываются
следующим вызовом по новому отпечатку. Если внешний писатель изменит
`fixpack-overlaps-review.json` одновременно с выполняющейся мутацией, его правка может
быть перезаписана чтением-изменением-записью сервера.

### Замеры

Базовые замеры до этапа 1D (инстанс Prism «Кайфик для димы»: 151 jar, ~191 МиБ,
`fixpack-index.json` отсутствует, ручные решения в
`config/fixpack/fixpack-overlaps-manual.json`; каждый запуск — новый процесс и пустой
временный `--cache-dir`; значения примерные):

| Сценарий | debug (`[profile.dev]`) | release |
| --- | --- | --- |
| `initialize` | ~2 мс | ~1 мс |
| Первый `get_pack_overview` (холодный анализ) | ~3.6 с | ~2.9 с |
| Повторный `get_pack_overview` (кэш) | ~2.3 мс | ~2.7 мс |
| `list_mods` из кэша (полные моды до 1D) | ~8.5 мс | ~9.3 мс |
| `list_overlap_candidates` из кэша (с сигналами до 1D) | ~3.1 мс | ~3.4 мс |

Во время холодного `get_pack_overview` по HTTP (`--http 127.0.0.1:<port>`):
`GET /health` ~1.8 мс, `ping` ~0.9 мс, `tools/list` ~1.5 мс — запросы не ждут анализа.
До 1D `set_overlap_verdict` на временной копии инстанса занимал ~2.6 с из-за двух полных
перечитываний сборки; после 1D мутация применяется к закэшированному анализу и не
перечитывает jar/индекс.

Замеры 1D (юнит-тест `brief_tool_responses_fit_token_budgets`, debug-тест, синтетическая
сборка: 150 модов, 60 проблем, 100 кандидатов, 300 предметов, 80 рецептов; компактный
JSON без отступов):

| Инструмент | Размер ответа | Бюджет |
| --- | --- | --- |
| `list_mods` (по умолчанию: краткий, limit 50) | 2319 Б | ≤ 4 КБ |
| `list_overlap_candidates` (по умолчанию: краткий, limit 20) | 2491 Б | ≤ 4 КБ |
| `search_items` (`query=copper`, limit 20) | 3965 Б | ≤ 4 КБ |
| `get_pack_overview` (по умолчанию, top 5 проблем) | 1933 Б | — |
| `get_item_recipes` (limit 20) | 509 Б | — |

Те же бюджеты проверяются для `list_mods`, `list_overlap_candidates` и `search_items` в
`crates/fixpack-mcp`; тест `verdict_mutations_reuse_cached_analysis` подтверждает, что
пакетное сохранение и очистка вердиктов не вызывают повторный анализ.

Дополнительно release-бинарь (stdio) на синтетической сборке из 150 jar и 300 предметов
(50 index-кандидатов), кэш прогрет: `list_mods` 2219 Б, `list_overlap_candidates` 2800 Б
(20 из 50), `search_items` 2925 Б (20 из 300), `get_item_recipes` 453 Б,
`get_pack_overview` 795 Б; `set_overlap_verdicts` на 2 вердикта — ~4.4 мс, следующий
`get_pack_overview` — ~1.8 мс, `list_overlap_candidates` с `decision=resolved` — ~1.6 мс
(чтения jar/индекса при мутации нет).

## Запасной HTTP-режим

```bash
target/debug/fixpack-mcp --pack /path/to/instance --http 127.0.0.1:7147
```

Тот же режим запускает кнопка «Запустить MCP» в UI (с выбором свободного порта и
app-cache).

- `POST /mcp` (и `POST /`) — один JSON-RPC запрос в теле, ответ `application/json`.
  Уведомление без `id` → `202 Accepted`; ошибка разбора JSON → JSON-RPC `-32700` с
  HTTP `200`.
- `POST` требует `Content-Type: application/json` (иначе `415`) и отклоняет
  кросс-доменные запросы браузера: нелокальный `Origin` или `Sec-Fetch-Site` не из
  `same-origin`/`none` → `403`. Это защита от CSRF с localhost, а не авторизация.
- `GET /health` → `{"status":"ok","server":"fixpack-mcp"}`.
- `GET /mcp` → `405 Method Not Allowed`; `DELETE /mcp` → `204 No Content`;
  `OPTIONS /mcp` и `/health` → `204` с `Allow`.
- Состояние сервера (открытая сборка и кэш) общее для всех запросов; каждое соединение
  обслуживается отдельным потоком, `Connection: close`.
- Лимиты: тело запроса ≤ 4 МиБ (`413`), строка заголовка ≤ 16 KiB (`431`), таймауты
  чтения/записи 10 с.
- Только локальный HTTP/1.1 без TLS и авторизации — не публикуйте порт наружу.
