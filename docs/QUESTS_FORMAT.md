# Формат книги квестов FTB Quests

Документ описывает формат книги квестов FTB Quests, как его понимает и поддерживает
FixPack: раскладку файлов, профили версий 1.20.x и 1.21.x, подмножество SNBT, структуру
данных и границы поддержки. Источники — исходники FTB Quests 1.20.1/1.21.1 (ветки
`1.20.1/main`, `1.21.1/main`), FTB Library 1.20.1 и доменная модель/адаптеры FixPack
(`domain/quest/`, `adapters/snbt.rs`, `adapters/quest_book.rs`).

## 1. Назначение и режимы

Книга квестов FTB Quests — набор SNBT-файлов в `config/ftbquests/quests/` инстанса
(клиентский инстанс: `<instance>/minecraft/config/ftbquests/quests/`). Прогресс игроков
хранится отдельно, в мире (папка `ftbquests` уровня, файлы TeamData), и в книгу не входит.

FixPack работает в двух режимах:

- **Редактирование** — книга формата 1.20.x или 1.21.x в SNBT: импорт, просмотр и
  сохранение изменений. Неизвестные поля, комментарии и порядок записей сохраняются;
  запись — только после preflight-диффа, подтверждения, бэкапа и проверки конфликтов.
- **Только чтение** — неподдерживаемая версия или раскладка (например, JSON5-книга
  `main` 26.1+ с split-lang): FixPack показывает объяснение и не записывает файлы.

## 2. Раскладка файлов

Корень книги — `config/ftbquests/quests/`:

| Путь | Назначение |
| --- | --- |
| `data.snbt` | Настройки книги по умолчанию и `version` (у 1.20.1, 1.21.1 и main — `13`). |
| `chapter_groups.snbt` | Группы глав: `{ chapter_groups: [ { id, title?, ... } ] }`. Группа по умолчанию не пишется; на неё ссылается `group: ""`. |
| `chapters/<filename>.snbt` | Одна глава: метаданные, `quests`, `quest_links`, `images` (1.21.x). `<filename>` — произвольное имя файла/поле `filename` главы, **не id**. |
| `reward_tables/<filename>.snbt` | Таблица наград (имя обычно hex-id, но произвольное). |
| `lang/<locale>.snbt` | 1.21.x: плоский файл переводов локали (`en_us`, `ru_ru`, ...), ключи — строки или списки строк. |
| `lang/<locale>/...` | Split-раскладка переводов (встречается в новых книгах); определяется по факту. В поддерживаемых 1.21.x-ветках — плоский `lang/<locale>.snbt`; split-раскладка относится к новому формату main 26.1+ и в FixPack не пишется. |
| `.fixpack-backups/<timestamp>/` | Служебная папка FixPack: полная копия папки квестов перед записью (история последних N бэкапов). Игрой не используется. |

Связи квестов между главами (`quest_links`) хранятся внутри файла главы, отдельного файла
связей нет. Неизвестные файлы и подпапки в корне книги FixPack не удаляет и не
переписывает.

## 3. Версии и профили

| Вариант | Формат | Поддержка FixPack |
| --- | --- | --- |
| FTB Quests 1.20.x (`1.20.1/main`) | SNBT, плоские тексты inline, item stack `Count`/`tag` | Редактирование (`QuestBookProfile::Legacy`) |
| FTB Quests 1.21.x (`1.21.1/main`, `1.21.11/main`) | SNBT, тексты в `lang/<locale>.snbt`, item stack `count`/`components` | Редактирование (`QuestBookProfile::Modern`) |
| FTB Quests `main` (26.1+) | JSON5 вместо SNBT + split-lang `lang/<locale>/...` | Только чтение с объяснением, без записи |

Все три ветки объявляют `version: 13` в `data.snbt`, поэтому профиль определяется не
только числом версии, а раскладкой и структурой файлов (наличие `lang/`, регистр
`Count`/`count`, `tag`/`components`).

Различия профилей:

- **Тексты.** 1.20.x: `title` (строка), `subtitle` (строка у квеста, список строк у главы),
  `description` (список строк) лежат прямо в файлах. 1.21.x: тексты вынесены в `lang/`,
  ключи `<тип>.<HEX>.<суффикс>`: `quest.<HEX>.title`, `quest.<HEX>.quest_subtitle`,
  `quest.<HEX>.quest_desc`, `chapter.<HEX>.title`, `chapter.<HEX>.chapter_subtitle`,
  `chapter_group.<HEX>.title`, `task.<HEX>.title`, `reward.<HEX>.title` и т.п.
  Устаревшие inline-поля 1.21.x читает и переносит в `en_us` при загрузке.
- **Item stack.** 1.20.x: строка `"namespace:path"` для простого стека или compound
  `{ id, Count, tag? }` (`tag` — NBT). 1.21.x: compound `{ id, count?, components? }`
  (`count` — int, `components` — data components). Для существующих значений ключи
  сохраняются как прочитаны; новые значения пишутся по правилам профиля книги.
- **ItemTask.** 1.20.x: `item` (строка/compound), `count` (long), `consume_items`,
  `only_from_crafting`, `match_nbt`, `weak_nbt_match`, `task_screen_only`. 1.21.x:
  `item` (compound), `count`, `consume_items`, `only_from_crafting`, `match_components`
  (`none`/`fuzzy`/`strict`), `task_screen_only`.
- **Прочие поля.** 1.21.x добавляет: `data.snbt` — `default_reward_team_by_type`,
  `fallback_locale`, `verify_on_load`, `suppress_all_autoclaiming`, `presets`, `preset`;
  глава — `hide_text_until_complete`, `preset`; квест — `disable_recipe_mod`,
  `dep_control_pts`, `dep_line_visibility`, `preset`; награда —
  `disable_reward_screen_blur`; типы задач — `interaction`; типы наград — `currency`;
  изображения главы получают `id`; связи — `hide_dependency_lines`,
  `dep_line_visibility`.

## 4. SNBT-подмножество FixPack

Парсер и писатель — собственные (`adapters/snbt.rs`), без новых зависимостей; грамматика
сверена с FTB Library (`SNBTParser`, `SNBTUtils`, `SNBT`), с осознанными отличиями.

### 4.1 Грамматика

- **Комментарии** — только целые строки: после ведущих пробелов строка начинается с `//`
  или `#` (внутри списков/массивов также допускается комментарий сразу после `,`, `;` или
  `[` до конца строки). Inline-комментариев в формате нет. UTF-8 как есть.
- **Пары ключ-значение** — разделитель `:` или `=`. Ключи без кавычек: буквы/цифры Unicode
  (включая кириллицу), `. _ - + ∞`; иначе кавычки.
- **Строки** — `"..."` или `'...'`; экранирование только `\" \\ \t \b \n \r \f`.
  Литеральный перевод строки внутри строки запрещён. `\uXXXX` не поддерживается.
- **Числа** — суффиксы `b`/`s`/`l`/`f`/`d` без учёта регистра. Без суффикса: `Int`, если
  влезает в `i32`; иначе `Double`, если токен разбирается как дробное число (так
  `7197061527498167330` — `Double`); иначе `String` (`7F16000000000001`, `1.20.1`,
  `1.5b` — строки). Long — только с суффиксом `L`/`l`.
- **Логические и специальные значения** — `true`/`false` → `Byte(1)`/`Byte(0)`;
  `null`/`end`/`END` → `End` (писатель выводит `null`); `Infinity`, `-Infinity`, `+Infinity`,
  `∞`, `-∞`, `+∞`, `NaN` и их варианты с `d`/`f` (точный список из FTB).
- **Списки** `[ ... ]` — запятые опциональны, повторные и хвостовые допустимы; пустой `[]`.
  Все не-комментарные элементы списка должны быть одного NBT-типа (как `ListTag`);
  комментарии при проверке игнорируются.
- **Массивы** `[B; ...]` (byte), `[I; ...]` (int), `[L; ...]` (long) — маркер
  регистронезависим, допускаются пробелы/переводы строк перед маркером и между маркером
  и `;`. Элементы разделяются запятыми и/или пробелами; принимается любой числовой тег
  с приведением к типу массива по правилам Java-кастов (сужение целых по младшим битам,
  float/double к int/long — усечение к нулю и насыщение, `NaN` → 0).
- **Compound** `{ ... }` — упорядоченный набор полей; запятые опциональны (в т.ч.
  хвостовая); пустой `{}`. Дубли ключей запрещены.
- **CRLF и кодировка.** Вход в UTF-8; CRLF принимается, позиции ошибок считаются по
  строкам; запись — каноническим LF.

### 4.2 Что сохраняется и чем FixPack отличается от FTB

Сохраняется всё, что есть в файле:

- порядок полей compound и порядок записей (FTB при записи может сортировать ключи,
  FixPack не сортирует);
- неизвестные поля и вложенные структуры — в `RawCompound`/`RawTag` как упорядоченные
  данные с исходными типами;
- комментарии `//` и `#` в compound и списках — по позициям между полями; игра при своей
  записи их вырезает, FixPack сохраняет (осознанное улучшение);
- типы чисел, массивы, значения `End` (при записи `null`), строки, логические значения.

Осознанные отклонения от FTB:

- **Строже ошибки вместо молчаливой потери:** неизвестная escape-последовательность и
  `\uXXXX` — ошибка (FTB молча отбрасывает неизвестный символ); дубль ключа — ошибка
  (FTB перезаписывает через `CompoundTag.put`); выход `b`/`s` за диапазон — ошибка;
  битый файл не парсится частично и не сохраняется.
- **Лимиты:** размер входа ≤ 128 МиБ, глубина вложенности ≤ 64; при превышении — ошибка с
  позицией.
- **Комментарии в числовых массивах** (`[B;`/`[I;`/`[L;`) принимаются, но **вырезаются**:
  NBT-массив не может их хранить, FTB также удаляет их до разбора.
- **Писатель кавычит не-ASCII ключи:** парсер принимает Unicode-буквы/цифры и `∞` в
  ключах (лояльно к FTB), но при записи ключ остаётся без кавычек только если он целиком
  из ASCII-безопасного множества `[A-Za-z0-9._+-]`, иначе берётся в `"..."` (гарантия
  читаемости для FTB). Значения-строки всегда пишутся в двойных кавычках.
- **Каноническая запись:** табы для вложенности, многострочные compound; списки с
  непустыми compound/комментариями — многострочные, остальные — inline; массивы — inline;
  `true`/`false` нормализуются в `1b`/`0b`, `End` — в `null`; числа пишутся с суффиксами
  типа (`9.0d`, `0.8f`, `7197061527498167330L`, `1b`). Есть компактный single-line режим
  для небольших узлов (например, icon/item).
- Нумерация `char::is_numeric` в Rust шире Java `Character.isDigit` (принимает также
  `No`/`Nl`, например `½`); парсер это допускает, писатель заключает такой ключ в кавычки.

## 5. Структура данных

Во всех файлах строковые id — hex-строки; поля с `?` необязательны (FTB пишет их только
при отличии от значения по умолчанию). Неизвестные поля сохраняются в `raw`.

### 5.1 `data.snbt`

| Поле | Тип | Профиль | Описание |
| --- | --- | --- | --- |
| `version` | int | оба | Версия формата; сейчас `13`. |
| `title`, `icon`, `tags` | строки/item stack/список строк | оба | Унаследованные поля корневого объекта (в 1.21.x `title` переносится в `lang/`). |
| `default_reward_team` | bool | оба | Награды командные по умолчанию. |
| `default_reward_team_by_type` | compound `id типа → bool` | 1.21.x | Переопределение командности по типу награды. |
| `default_consume_items` | bool | оба | Расходовать предметы в задачах по умолчанию. |
| `default_autoclaim_rewards` | string | оба | `disabled`/`enabled`/`no_toast`/`invisible` (карта по умолчанию). |
| `default_quest_shape` | string | оба | Форма квеста по умолчанию (`circle`, `square`, ...). |
| `default_quest_disable_jei` | bool | оба | Отключать JEI/REI в квестах по умолчанию. |
| `emergency_items` | список item stack | оба | Аварийные предметы. |
| `emergency_items_cooldown` | int | оба | Кулдаун аварийных предметов. |
| `drop_loot_crates` | bool | оба | Выпадение лут-крейтов. |
| `loot_crate_no_drop` | compound | оба | Веса `{ passive, monster, boss }`. |
| `disable_gui` | bool | оба | Отключить GUI книги. |
| `grid_scale` | double | оба | Масштаб сетки (по умолчанию `0.5`). |
| `pause_game` | bool | оба | Пауза игры в интерфейсе книги. |
| `lock_message` | string | оба | Сообщение блокировки. |
| `progression_mode` | string | оба | `linear`/`flexible` (по умолчанию `linear`). |
| `detection_delay` | int | оба | Задержка детекции (по умолчанию `20`). |
| `drop_book_on_death` | bool | оба | Выпадение книги при смерти. |
| `show_lock_icons` | bool | оба | Иконки замков. |
| `hide_excluded_quests` | bool | оба | Скрывать исключённые квесты. |
| `fallback_locale` | string | 1.21.x | Запасная локаль переводов (по умолчанию `en_us`). |
| `verify_on_load` | bool | 1.21.x | Проверять зависимости при загрузке. |
| `suppress_all_autoclaiming` | bool | 1.21.x | Подавить автополучение наград. |
| `presets`, `preset` | compound/string | 1.21.x | Визуальные пресеты и пресет по умолчанию. |

### 5.2 Глава (`chapters/<filename>.snbt`)

| Поле | Тип | Описание |
| --- | --- | --- |
| `id` | hex-id | Id главы. |
| `filename` | string | Имя файла без `.snbt` (произвольное, не id; в 1.21.x санитизируется/в нижнем регистре). |
| `group` | hex-id или `""` | Группа глав; пустая строка — группа по умолчанию. |
| `order_index` | int | Порядок главы внутри группы. |
| `title`, `subtitle` | 1.20.x: string / list<string>; 1.21.x: ключи `lang` | Заголовок и подзаголовок. |
| `icon` | item stack | Иконка главы. |
| `tags` | list<string> | Теги объекта. |
| `always_invisible` | bool | Глава всегда невидима. |
| `default_quest_shape`, `default_quest_size`, `default_hide_dependency_lines` | string/double/bool | Значения по умолчанию для квестов главы. |
| `default_min_width` | int | Минимальная ширина квестов. |
| `progression_mode` | string | `default`/`linear`/`flexible`. |
| `consume_items` | тристат bool | Расход предметов в задачах. |
| `hide_quest_details_until_startable`, `hide_quest_until_deps_visible`, `hide_quest_until_deps_complete` | bool | Флаги скрытия квестов. |
| `hide_text_until_complete` | bool | 1.21.x: скрывать текст до завершения. |
| `default_repeatable_quest`, `require_sequential_tasks` | bool | Повторяемость и порядок задач по умолчанию. |
| `autofocus_id` | hex-id | Квест автофокуса. |
| `preset` | string | 1.21.x: визуальный пресет главы. |
| `images` | список compound | Изображения главы (координаты, размер, `image`, цвет, порядок; в 1.21.x с `id` и доп. полями). |
| `quests` | список compound | Квесты главы (см. 5.3). |
| `quest_links` | список compound | Связи на квесты других глав: `id`, `linked_quest` (hex), `x`, `y`, `shape?`, `size?`, в 1.21.x `hide_dependency_lines`, `dep_line_visibility`. |

### 5.3 Квест

| Поле | Тип | Описание |
| --- | --- | --- |
| `id` | hex-id | Id квеста. |
| `x`, `y` | double | Координаты на канвасе. |
| `shape`, `size`, `icon_scale` | string/double | Внешний вид. |
| `icon` | item stack | Иконка. |
| `title`, `subtitle`, `description` | 1.20.x: string/string/list<string>; 1.21.x: `lang`-ключи | Тексты квеста. |
| `tags` | list<string> | Теги. |
| `dependencies` | list<hex-id> | Зависимости (в 1.20.x встречается legacy int-array; сохраняется как `QuestRef` с исходным текстом). |
| `dependency_requirement`, `min_required_dependencies` | string/int | Условия зависимостей (`all_completed`/`one_completed`/...). |
| `hide_dependency_lines`, `hide_until_deps_visible`, `hide_until_deps_complete`, `hide_details_until_startable`, `hide_text_until_complete`, `require_sequential_tasks`, `can_repeat` | тристат bool | Флаги поведения (отсутствие — значение по умолчанию). |
| `hide_dependent_lines`, `optional`, `invisible`, `ignore_reward_blocking`, `hide_lock_icon` | bool | Флаги; `invisible` — скрыт до завершения. |
| `invisible_until_tasks`, `max_completable_dependents`, `repeat_cooldown`, `min_width` | int | Числовые параметры. |
| `guide_page`, `progression_mode`, `preset` | string | Страница гайда, режим прогресса, пресет (1.21.x). |
| `disable_recipe_mod` | тристат bool | 1.21.x: отключить рецепты мода. |
| `dep_control_pts`, `dep_line_visibility` | compound | 1.21.x: точки линий зависимостей и их видимость. |
| `tasks`, `rewards` | списки compound | Задачи и награды (см. 5.4, 5.5). |

### 5.4 Задача

Общие поля: `id` (hex), `type` (имя типа; для встроенных типов `ftbquests` — без
неймспейса, для внешних — `namespace:path`), `title?` (1.20.x inline / 1.21.x lang),
`icon?`, `tags?`, `optional_task?`.

Типы задач:

- 1.20.1: `item`, `custom`, `xp`, `dimension`, `stat`, `kill`, `location`, `checkmark`,
  `advancement`, `observation`, `biome`, `structure`, `gamestage`, `fluid`;
- 1.21.1: то же + `interaction`;
- платформенные (обе ветки): `forge_energy` (Forge/NeoForge), `tech_reborn_energy`
  (Fabric).

`ItemTask` (оба профиля): `item` (1.20.x — строка `ns:id` или compound `{ id, Count, tag? }`;
1.21.x — compound `{ id, count?, components? }`), `count` (long — отдельное количество
задачи), `consume_items`, `only_from_crafting`, `task_screen_only`; в 1.20.x также
`match_nbt`, `weak_nbt_match`, в 1.21.x — `match_components` (`none`/`fuzzy`/`strict`).

Неизвестный тип (`Unknown`) сохраняется строкой и сырым узлом; его поля не редактируются,
но переносятся при сохранении без изменений.

### 5.5 Награда

Общие поля: `id` (hex), `type`, `title?` (1.20.x inline / 1.21.x lang), `icon?`, `tags?`,
`team_reward?` (тристат bool), `auto?` (`default`/`disabled`/`enabled`/`no_toast`/
`invisible`), `exclude_from_claim_all?`, `ignore_reward_blocking?`, в 1.21.x
`disable_reward_screen_blur?`.

Типы наград:

- 1.20.1: `item`, `choice`, `all_table`, `random`, `loot`, `command`, `custom`, `xp`,
  `xp_levels`, `advancement`, `toast`, `gamestage`;
- 1.21.1: то же + `currency`.

Поля наград: `item` (item stack), `count`, `random_bonus`, `only_one` (item-награда);
`xp`, `xp_levels`; `command` (+ 1.20.x `elevate_perms`/`silent`, 1.21.x
`permission_level`/`silent`/`feedback_message`); `table_id` (long) и `table_data` (random/
loot/choice/all_table); `amount` (currency, long); `weight` (float, если != 1).
Неизвестные типы — как у задач: строковый тип + `RawCompound`, не редактируются.

### 5.6 Таблица наград

`reward_tables/<filename>.snbt`: `id` (hex), `order_index` (int), `title`/`icon`/`tags`,
`empty_weight` (float, если != 0), `loot_size` (int), `hide_tooltip?`, `use_title?`,
`rewards` (список compound: поля награды, `id` в 1.21.x, `type` для не-item наград,
`weight` если != 1), `loot_crate?` (compound), `loot_table_id?` (string).

### 5.7 Идентификаторы

- Id — 16 hex-цифр, каноническая запись `%016X` (верхний регистр), сравнение, хэширование
  и сортировка регистронезависимые. Существующие id сохраняются как есть (включая регистр
  букв); при разборе ссылок принимаются hex-строки, а для `dependencies` 1.20.x — и
  legacy-числа.
- Id `1` зарезервирован за корнем книги, `0` — «нет объекта».
- Пространство id общее для книги: группы, главы, изображения глав (1.21.x), связи,
  квесты, задачи, награды, таблицы наград и их награды.
- Новые id FixPack генерирует детерминированно из seed (FNV-1a, старший бит не ставится,
  значения `0`/`1` пропускаются), обходя занятые id книги; формат — `%016X` в верхнем
  регистре.

## 6. Ограничения FixPack

- **Неизвестные типы задач и наград** не редактируются: показываются как «неизвестный
  тип», исходный узел хранится в `raw` и записывается обратно без потерь.
- **Тексты 1.21.x** — только плоский `lang/<locale>.snbt`; существующие inline-поля
  читаются как legacy, новые/изменённые тексты пишутся в `lang/` с ключами по каноническому
  `%016X`-id. Split-раскладка `lang/<locale>/...` и JSON5-книги `main` 26.1+ не
  поддерживаются (режим только чтения с объяснением).
- **Комментарии в числовых массивах** не сохраняются (см. 4.2); комментарии в compound и
  списках сохраняются.
- **Сохранение:** preflight-дифф изменяемых/добавляемых файлов и подтверждение; полный
  бэкап папки квестов в `.fixpack-backups/<timestamp>/`; атомарная запись (temp в той же
  папке + rename); записываются только изменённые файлы; после записи файлы перечитываются
  (`reimported`) и валидируются без индекса — результат повторной валидации возвращается в
  `QuestSaveResult.issues` (структурная валидация с индексом доступна отдельным сценарием
  `validate_quest_book`); неизвестные файлы и поля не удаляются. Перед записью проверяется
  конфликт внешних изменений по mtime/sha1 относительно момента импорта — при расхождении
  запись отклоняется с предложением перечитать книгу. Игра должна быть закрыта.
- **Неподдерживаемая версия/раскладка** — без записи; ошибки SNBT (`SnbtError`) содержат
  понятное сообщение, позицию (строка/столбец с 1) и фрагмент входа; частично битый файл не
  сохраняется.
- **Лимиты:** файл SNBT ≤ 128 МиБ, глубина вложенности ≤ 64; таблицы наград разбираются в
  типизированную модель (`domain/quest/reward_table.rs`: `RewardTable`, `RewardTableEntry`,
  `LootCrate`, `EntityWeight`) с сохранением исходных полей в `raw`, их id входят в общее
  пространство id книги.

## 7. Источники

- FTB Quests: https://github.com/FTBTeam/FTB-Quests
  - ветки `1.20.1/main`, `1.21.1/main`, `main` (26.1+): `ServerQuestFile.java`,
    `BaseQuestFile.java`, `Chapter.java`, `Quest.java`, `QuestObjectBase.java`,
    `ChapterImage.java`, `QuestLink.java`, `TaskTypes.java`, `RewardTypes.java`,
    `task/ItemTask.java`, `reward/Reward.java`, `reward/ItemReward.java`,
    `loot/RewardTable.java`, `translation/TranslationManager.java`,
    `translation/TranslationTable.java`, `translation/TranslationKey.java`.
- FTB Library: https://github.com/FTBTeam/FTB-Library
  - ветка `1.20.1/main`: `common/src/main/java/dev/ftb/mods/ftblibrary/snbt/SNBTParser.java`,
    `SNBTUtils.java`, `SNBT.java`.
- FixPack: `docs/PLAN.md` §5; `crates/fixpack-core/src/domain/quest/` (`mod.rs`,
  `reward_table.rs`, `validate.rs`); `crates/fixpack-core/src/adapters/snbt.rs`,
  `crates/fixpack-core/src/adapters/quest_book.rs`.
