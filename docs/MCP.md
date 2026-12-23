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
cargo build -p fixpack-mcp
target/debug/fixpack-mcp --help
```

Флаги:

| Флаг | Описание |
| --- | --- |
| `--pack <path>` | Сразу открыть инстанс Prism/MultiMC, папку сборки, папку `mods` или папку с jar. Иначе агент вызывает инструмент `open_pack`. |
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

- `initialize` — возвращает `protocolVersion` (эхо версии клиента или `2025-03-26`),
  `capabilities.tools`, `serverInfo` и `instructions` с описанием сценария.
- `notifications/initialized` и другие уведомления без `id` игнорируются.
- `ping` → `{}`.
- `tools/list` → список инструментов со схемами аргументов.
- `tools/call` → `{ "content": [{ "type": "text", "text": "<JSON>" }] }`; ошибки
  валидации/выполнения возвращаются как `isError: true` с русским текстом, ошибки
  JSON-RPC — коды `-32700` (parse), `-32600` (invalid request), `-32601` (unknown
  method), `-32602` (invalid params/unknown tool), `-32603` (internal).

## Инструменты

| Инструмент | Аргументы | Назначение |
| --- | --- | --- |
| `open_pack` | `path`, `indexPath?` | Открыть сборку и вернуть обзор. |
| `get_pack_overview` | — | Метаданные сборки, сводка, проблемы, статус индекса, счётчики повторов/дублей и предупреждения проверки. |
| `list_mods` | `query?` | Список модов (фильтр по `modId`/названию/описанию). |
| `get_mod` | `modId` | Мод по `modId` или ключу узла: метаданные, зависимости, связанные проблемы. |
| `list_overlap_candidates` | `source?` (`all`/`rule`/`index`), `modId?` | Кандидаты правил/jar (`rule:<category>`) и пересечения по индексу (`index:<a>:<b>`) с причинами, сигналами и текущими вердиктами, плюс `suggestedPairs`. |
| `set_overlap_verdict` | `candidateId`, `verdict`, `reason`, `confidence?`, `category?` | Сохранить/заменить вердикт ИИ для существующего кандидата. |
| `clear_overlap_verdict` | `candidateId` | Удалить сохранённый вердикт ИИ кандидата. |
| `suggest_overlap_pair` | `mods: [a, b]`, `verdict`, `reason`, `confidence?`, `category?` | Предложить пару двух разных существующих модов, которой нет среди кандидатов. |
| `remove_suggested_pair` | `mods: [a, b]` | Удалить ранее предложенную пару (порядок модов не важен). |
| `search_items` | `query?`, `modId?`, `tag?`, `limit?` | Поиск предметов в загруженном индексе (до 200 за вызов, по умолчанию 50). |
| `get_item_recipes` | `itemId`, `limit?` | Рецепты, где предмет — выход (`asOutput`) или ингредиент (`asIngredient`). |

Вердикты: `same_function` (одно и то же), `different` (не одно и то же),
`compatible_addition` (совместимое дополнение). `confidence`: `high`, `medium` или `low`.
Для `suggest_overlap_pair` допустимы только `same_function` и `compatible_addition`.

Проверки при сохранении:

- `candidateId` должен существовать в текущем анализе (`rule:…` или `index:…` в любом
  порядке модов); `index:`-ID нормализуется к отсортированному виду.
- `mods` в `suggest_overlap_pair`/`remove_suggested_pair` — ровно два разных непустых
  `modId`; для предложения оба мода должны быть в сборке.
- `reason` обязателен и не может быть пустым.
- Пара, уже найденная среди кандидатов (правило или `indexSimilarities`), через
  `suggest_overlap_pair` отклоняется — для неё нужен `set_overlap_verdict`.
- Ответ `set_overlap_verdict`/`clear_overlap_verdict` содержит `effective` — итоговый
  вердикт с учётом приоритета ручных решений (`source: "ai"` или `"user"`) и
  `overriddenByUser`. Ручные решения пользователя из UI сервер не перезаписывает.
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
