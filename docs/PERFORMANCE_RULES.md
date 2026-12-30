# Правила статического анализа производительности

Документ описывает статические правила вкладки «Производительность» FixPack
(`domain/performance.rs`, каталог `performance_rules()`, адаптер
`adapters/client_config.rs`, сценарий `application::analyze_fps*`). Это эвристики по
установленным модам и прочитанным клиентским настройкам, а не измерения и не гарантия
прироста FPS: FixPack не запускает игру и не оценивает FPS в числах. Конфиги только
читаются; автоприменения и записи файлов нет.

## 1. Источники данных

- **Моды** — метаданные jar из обычного импорта сборки (`ModDescriptor`: `id`, `loader`,
  `dependencies`). OptiFine может не иметь `mods.toml`/`fabric.mod.json`: для jar с именем
  `OptiFine_*.jar` или `optifine.jar` (без собственных метаданных) адаптер сборки
  синтезирует мод с id `optifine`.
- **`options.txt`** — файл в игровой директории (`<instance>/minecraft/options.txt` или
  рядом с папкой `mods`). Читается как UTF-8 с lossy-заменой, BOM отбрасывается; строки без
  `:` и неизвестные ключи пропускаются. Отсутствие файла — не ошибка (пустой снимок);
  ошибка I/O (например, каталог вместо файла) даёт пустой снимок и предупреждение в
  `PerformanceReport.configWarnings`.
- **`shaderpacks/`** — каталог в игровой директории. В `shaderPacks` попадают имена
  подкаталогов и файлов `*.zip` (отсортированные); отсутствие каталога — пустой список.

Числовые значения из `options.txt` читаются как `u32` без ограничения диапазона
(необычные значения проходят как есть); строковые — только из документированных значений.
Отсутствующие поля (`null` в JSON) пропускаются правилами молча и не дают ложных находок.

### 1.1 Значения `options.txt`

| Ключ `options.txt` | Поле `ClientConfigSnapshot` | Разбор |
| --- | --- | --- |
| `renderDistance` | `renderDistance` | `u32` |
| `simulationDistance` | `simulationDistance` | `u32` (1.18+) |
| `graphicsMode` | `graphics` | `0` → `fast`, `1` → `fancy`, `2` → `fabulous` |
| `particles` | `particles` | `0` → `all`, `1` → `decreased`, `2` → `minimal` |
| `entityShadows` | `entityShadows` | `true`/`false` |
| `enableVsync` | `vsync` | `true`/`false` |
| `maxFps` | `maxFps` | `u32` |
| `mipmapLevels` | `mipmapLevels` | `u32` |
| `biomeBlendRadius` | `biomeBlendRadius` | `u32` |
| `renderClouds` / `clouds` | `clouds` | `false`/`fast`/`true`/`fancy` (в нижнем регистре) |
| `ao` | `ambientOcclusion` | `true` → `1`, `false` → `0` |

Источник фактов: <https://minecraft.wiki/w/Options.txt_(Java_Edition)>.

## 2. Каталог правил (14)

Приоритеты: `high` (высокий), `medium` (средний), `low` (низкий). Категории:
`rendering` (Рендеринг), `mods` (Моды), `config` (Конфигурация), `shaders` (Шейдеры).
Находки сортируются по приоритету, затем по `ruleId`, `modIds` и сообщению.

| id | Категория | Приоритет | Условие срабатывания | Рекомендуемое действие |
| --- | --- | --- | --- | --- |
| `renderer_conflict` | rendering | high | Установлено ≥2 рендер-мода из `sodium`, `embeddium`, `rubidium`, `magnesium`. | Оставить один рендер-мод, убрать остальные. |
| `optifine_conflict` | rendering | high | Установлен `optifine` вместе с любым из `sodium`, `embeddium`, `rubidium`, `iris`, `oculus`. | Удалить OptiFine или конфликтующие моды. |
| `optifine_recommendation` | rendering | low | Установлен `optifine` без конфликтующих рендер/шейдер-модов. | Рассмотреть Sodium + Iris (Fabric/NeoForge) или Embeddium + Oculus (Forge/NeoForge). |
| `shader_packs_without_loader` | shaders | medium | В `shaderpacks/` есть паки, но не установлен ни один загрузчик шейдеров (`iris`, `oculus`, `optifine`). | Установить Iris (Fabric/NeoForge), Oculus (Forge/NeoForge) или OptiFine. |
| `shader_loader_mismatch` | shaders | medium | `iris` установлен в сборке с загрузчиком Forge **или** `oculus` — с загрузчиком Fabric. | Для Forge использовать Oculus, для Fabric — Iris. |
| `heavy_mod` | mods | medium | Установлен известный тяжёлый мод: `dynamiclights`, `distanthorizons`, `immersive_portals`, `physicsmod` (находка на каждый мод). | Снизить нагрузку в настройках мода или убрать его, если он не нужен. |
| `functional_overlap` | mods | medium | ≥2 мода одной категории из каталога `CATEGORIES` (`renderer`, `minimap`, `hud`; id берутся через `items::category_known_ids`). Для `renderer` правило пропускается, если уже сработало `renderer_conflict` или `optifine_conflict` с конфликтом. | Оставить один мод категории. |
| `config_render_distance` | config | high | `renderDistance > 16`. | Снизить до `12` или ниже (`suggestedValue = 12`). |
| `config_simulation_distance` | config | medium | `simulationDistance > 16`. | Снизить до `12`. |
| `config_particles` | config | low | `particles == all`. | Переключить на `decreased` (или `minimal`). |
| `config_entity_shadows` | config | medium | `entityShadows == true`. | Отключить тени сущностей (`false`). |
| `config_mipmap_levels` | config | low | `mipmapLevels == 4`. | Снизить мипмаппинг до `0` (или `2`). |
| `config_biome_blend` | config | low | `biomeBlendRadius >= 5`. | Снизить до `2` или меньше. |
| `config_clouds` | config | low | `clouds` равно `fancy` или `true`. | Отключить облака (`false`) или выбрать быстрые (`fast`). |

Каждая находка (`PerformanceFinding`) содержит `ruleId`, `category`, `priority`,
русское `message` с конкретными значениями, `currentValue`/`suggestedValue` (если
применимо), `modIds` (затронутые моды для перехода из UI/отчёта) и ссылается на правило
каталога `performance_rules()` (id, категория, приоритет, заголовок).

### 2.1 Тяжёлые моды

- `dynamiclights` (Dynamic Lights) — обновление освещения от предметов/сущностей; при
  большом числе источников возможны просадки и подёргивания:
  <https://github.com/Tschipcraft/dynamiclights/wiki>.
- `distanthorizons` (Distant Horizons) — упрощённый рельеф за обычной дальностью; нагрузка
  на CPU/GPU, при подёргиваниях помогает снижение нагрузки в настройках мода:
  <https://modrinth.com/mod/distanthorizons>.
- `immersive_portals` (Immersive Portals) — рендер через порталы и загрузка удалённых
  чанков увеличивают нагрузку:
  <https://qouteall.fun/immptl/wiki/#will-the-portal-impact-performance>.
- `physicsmod` (Physics Mod) — симуляция физики и разрушений нагружает процессор:
  <https://modrinth.com/mod/physicsmod>.

### 2.2 Рендер- и шейдер-моды

- Sodium: <https://modrinth.com/mod/sodium>
- Embeddium: <https://modrinth.com/mod/embeddium>
- Rubidium: <https://modrinth.com/mod/rubidium>
- Magnesium: <https://modrinth.com/mod/magnesium>
- Iris: <https://modrinth.com/mod/iris>
- Oculus: <https://modrinth.com/mod/oculus>

Категории `functional_overlap` (`renderer`, `minimap`, `hud`) и их `known_ids`
переиспользуются из каталога `domain/items.rs::CATEGORIES` через `category_known_ids`;
отдельного дублирующего списка в правилах производительности нет.

## 3. Ограничения

- Правила — эвристики без обещаний прироста FPS и без измерений; снижение нагрузки
  зависит от сборки, железа и настроек модов.
- Конфиги только читаются; автоприменения рекомендуемых значений нет.
- `sodium-options.json`, `embeddium-options.json` и `iris.properties` не читаются (нет
  полей в снимке и правил); `ClientConfigSnapshot` покрывает только `options.txt` и
  `shaderpacks/`.
- Проверки `environment` (клиентские/серверные моды) отложены и не входят в эти правила.
- Нечитаемые/битые `options.txt` и `shaderpacks/` не роняют анализ: используется пустой
  снимок, ошибка чтения попадает в `configWarnings`.
- Пути, версии и прочие данные вне перечисленных полей снимка не влияют на находки.

## 4. Spark-профили

Spark — профайлер JVM/сервера и клиента Minecraft. Вкладка «Производительность» умеет
разбирать сохранённый полный JSON-экспорт: на странице профиля
`https://spark.lucko.me/<код>` скачайте JSON или откройте ссылку
`https://spark.lucko.me/<код>?raw=1&full=1` и сохраните файл (ожидается `sparkVersion: 2`,
`type: "sampler"`). Нативный `.sparkprofile` (protobuf), lite-экспорт без `threads`,
профили heap/health и старый gzip-JSON v1.x не поддерживаются — ядро возвращает понятную
ошибку с подсказкой экспортировать JSON. Разбор локальный, файл только читается (лимит
50 МиБ); логин/UUID, конфиги серверов, JVM-аргументы и координаты в сводку не попадают.

### 4.1 Что показывается

- **Сводка:** тип платформы (сервер/клиент/прокси/приложение), имя и версия, версия
  Minecraft и Spark, начало/конец, длительность, интервал сэмплирования, число тиков.
- **Серверные метрики (если есть в профиле):** TPS (1/5/15 мин), MSPT (среднее, медиана,
  95-й перцентиль, макс, мин за 1 и 5 мин), heap used/max. В клиентском профиле это
  метрики встроенного сервера; если их нет — блок так и пишет.
- **Горячие точки:** до 50 методов, отсортированных по self-времени; `класс#метод:строка`
  (строка — если известна), `self` и `total` в мс, доля в процентах и CSS-полоса
  пропорционально доле. Источник: мод (чип с переходом в «Моды»), Vanilla, Загрузчик,
  Система или Неизвестно.
- **Доли по модам (`modShare`):** суммарное self-время по источникам с полосами;
  специальные источники `minecraft`/`loader`/`system`/`unknown` показываются без чипа.
- **Связанные моды (`correlatedMods`):** id источников профиля, совпавшие с
  установленными модами сборки (без учёта регистра); заполняется, когда разбор идёт из
  открытой сборки.
- **Окна времени (`windows`):** компактная таблица тиков, TPS, MSPT (медиана/макс), CPU
  процесса/системы и длительности окна.
- В `.md`-отчёт добавляется раздел «Горячие точки» (сводка, топ-20 и доли по модам), в
  `.json` — поле `spark`; только если профиль загружен.

### 4.2 Как читать проценты

- `self` узла = сумма времён узла минус прямые дочерние вызовы; `total` — включая
  потомков (inclusive). Доля считается от **общего времени всех потоков всех окон**
  профиля, которое включает и сон/ожидания (`Unsafe.park`, `Object.wait`,
  `Thread.sleep`, `LockSupport.park*`), поэтому проценты в сумме не дают 100% и для
  активной нагрузки обычно заметно меньше 100%.
- Сон-фреймы исключены из списка горячих точек и из долей по модам, чтобы ожидания не
  выглядели как работа CPU.
- Источник определяется по картам `methodSources` → `lineSources` → `classSources`
  (лямбды/прокси `$$Lambda…`/`$proxy…` сводятся к базовому классу); только при отсутствии
  записи в картах действует фолбэк по префиксу класса (`net.minecraft.`/`com.mojang.` →
  Vanilla, `net.neoforged.`/`net.fabricmc.loader.`/`net.minecraftforge.` → Загрузчик,
  `java.`/`jdk.`/`sun.`/`org.lwjgl.`/`com.google.` → Система). Поэтому mixin-фреймы на
  ванильных классах попадают к моду.
- Spark **не измеряет FPS**: клиентский профиль показывает горячие точки потоков клиента,
  включая рендер-поток; TPS/MSPT — метрики серверного тика (в клиентском профиле — только
  если их собрал встроенный сервер). Никаких оценок FPS FixPack не делает.
