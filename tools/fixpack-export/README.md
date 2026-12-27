# FixPack Export

Маленький мод для NeoForge, который выгружает компактный `fixpack-index.json`
(предметы, рецепты, теги и творческие вкладки) для приложения FixPack. Никаких сетевых
вызовов и телеметрии.

## Сборка

Нужны JDK 21 (Gradle/NeoFormRuntime и сборка 1.21.1), JDK 17 (компиляция мода для 1.20.1)
и сеть для первой загрузки зависимостей NeoForge/Gradle. Gradle wrapper зафиксирован в
репозитории (`./gradlew`).

`tools/fixpack-export/` — корневой Gradle-проект из трёх подпроектов:

- `common/` — чистый Java без Minecraft API: DTO индекса, детерминированная сортировка,
  JSON-сериализация, атомарная запись и координатор фонового экспорта;
- `neoforge-1.21.1/` — NeoForge 21.1.x, Minecraft 1.21.1 (JDK 21);
- `neoforge-1.20.1/` — NeoForge 47.x, Minecraft 1.20.1 (JDK 17).

```bash
cd tools/fixpack-export
./gradlew build                      # оба мода и common
./gradlew :neoforge-1.21.1:build     # только 1.21.1
./gradlew :neoforge-1.20.1:build     # только 1.20.1
# jar-файлы:
#   neoforge-1.21.1/build/libs/fixpack_export-0.2.0.jar
#   neoforge-1.20.1/build/libs/fixpack_export-0.2.0.jar
```

Если Gradle не находит установленный JDK (например, JDK лежит в нестандартном месте),
укажите пути явно:
`./gradlew -Porg.gradle.java.installations.paths=/path/to/jdk-17,/path/to/jdk-21 build`.

CI (`.github/workflows/ci.yml`, джоба `export-mod`) собирает оба подпроекта под JDK 17/21
и прикладывает jar как артефакты.

Скопируйте jar в папку `mods` сборки, запустите игру и выполните (нужны права
оператора — в одиночной игре это включённые читы):

```
/fixpack export
```

Экспорт выполняется в фоне: снимок реестров снимается на серверном потоке, JSON
сериализуется и атомарно записывается в отдельном worker-потоке. Команда сразу отвечает,
что экспорт запущен, результат или ошибка приходят в чат после завершения; повторный
экспорт во время записи отклоняется.

Файл появится:

- клиентский инстанс (Prism/MultiMC/CurseForge): `<game dir>/fixpack-index.json`;
- выделенный сервер: `<game dir>/config/fixpack/fixpack-index.json`.

Для каждого предмета записывается `creativeTab` — первая по алфавиту ID творческая вкладка
(без `minecraft:search` и `minecraft:inventory`), где он показывается; если вкладки собрать
не удалось, индекс пишется без этого поля и экспорт не падает.

После этого откройте сборку в FixPack — вкладка «Предметы» подхватит файл
(при необходимости пересоздайте индекс командой `/fixpack export` ещё раз).

Формат файла и ограничения описаны в `docs/INDEX_FORMAT.md`.
