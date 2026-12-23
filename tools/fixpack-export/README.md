# FixPack Export

Маленький мод для NeoForge, который выгружает компактный `fixpack-index.json`
(предметы, рецепты, теги) для приложения FixPack. Никаких сетевых вызовов и телеметрии.

## Сборка

Нужны JDK 21 (для 1.21.1) / JDK 17 (для 1.20.1) и Gradle 8.x. В проекте два независимых
Gradle-проекта:

- `neoforge-1.21.1/` — NeoForge 21.1.x, Minecraft 1.21.1;
- `neoforge-1.20.1/` — NeoForge 47.x, Minecraft 1.20.1.

```bash
cd tools/fixpack-export/neoforge-1.21.1
gradle build
# jar появится в build/libs/fixpack_export-0.1.0.jar
```

Скопируйте jar в папку `mods` сборки, запустите игру и выполните (нужны права
оператора — в одиночной игре это включённые читы):

```
/fixpack export
```

Файл появится:

- клиентский инстанс (Prism/MultiMC/CurseForge): `<game dir>/fixpack-index.json`;
- выделенный сервер: `<game dir>/config/fixpack/fixpack-index.json`.

После этого откройте сборку в FixPack — вкладка «Предметы» подхватит файл
(при необходимости пересоздайте индекс командой `/fixpack export` ещё раз).

Формат файла и ограничения описаны в `docs/INDEX_FORMAT.md`.
