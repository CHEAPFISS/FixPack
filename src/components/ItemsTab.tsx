import { useEffect, useMemo, useState } from "react";

import { plural } from "../lib/format";
import type {
  ItemEntry,
  ItemIndexErrorKind,
  ItemIndexView,
  RecipeEntry,
} from "../lib/types";

interface ItemsTabProps {
  items: ItemIndexView;
  /** Map of modId -> graph node key for mods present in the pack. */
  modKeysById: Map<string, string>;
  onSelectMod: (key: string) => void;
  /** Lets the user point at an index file outside the instance. */
  onPickIndex: () => void;
}

/** Renders at most this many item rows; search should narrow larger indexes. */
const MAX_ROWS = 500;

const ERROR_TITLES: Record<ItemIndexErrorKind, string> = {
  io: "Не удалось прочитать индекс",
  parse: "Файл индекса повреждён",
  unsupportedVersion: "Неподдерживаемая версия индекса",
};

export function ItemsTab({ items, modKeysById, onSelectMod, onPickIndex }: ItemsTabProps) {
  const [query, setQuery] = useState("");
  const [modFilter, setModFilter] = useState("");
  const [tagFilter, setTagFilter] = useState("");
  const [tabFilter, setTabFilter] = useState("");
  const [limit, setLimit] = useState(MAX_ROWS);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  useEffect(() => {
    if (selectedId && !items.items.some((item) => item.id === selectedId)) {
      setSelectedId(null);
    }
  }, [items.items, selectedId]);

  const modIds = useMemo(() => {
    const ids = new Set(items.items.map((item) => item.modId));
    return [...ids].sort((a, b) => a.localeCompare(b));
  }, [items.items]);

  const tagIds = useMemo(() => {
    const tags = new Set<string>();
    for (const item of items.items) {
      for (const tag of item.tags) {
        tags.add(tag);
      }
    }
    return [...tags].sort((a, b) => a.localeCompare(b));
  }, [items.items]);

  const tabIds = useMemo(() => {
    const tabs = new Set<string>();
    for (const item of items.items) {
      if (item.creativeTab) {
        tabs.add(item.creativeTab);
      }
    }
    return [...tabs].sort((a, b) => a.localeCompare(b));
  }, [items.items]);

  useEffect(() => {
    if (tabFilter && !tabIds.includes(tabFilter)) {
      setTabFilter("");
    }
  }, [tabFilter, tabIds]);

  useEffect(() => {
    setLimit(MAX_ROWS);
  }, [query, modFilter, tagFilter, tabFilter, items.items]);

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return items.items.filter((item) => {
      if (modFilter && item.modId !== modFilter) {
        return false;
      }
      if (tagFilter && !item.tags.includes(tagFilter)) {
        return false;
      }
      if (tabFilter && item.creativeTab !== tabFilter) {
        return false;
      }
      if (needle.length === 0) {
        return true;
      }
      return (
        item.name.toLowerCase().includes(needle) ||
        item.id.toLowerCase().includes(needle) ||
        item.tags.some((tag) => tag.toLowerCase().includes(needle)) ||
        (item.creativeTab ?? "").toLowerCase().includes(needle)
      );
    });
  }, [items.items, query, modFilter, tagFilter, tabFilter]);

  const selected = selectedId
    ? (items.items.find((item) => item.id === selectedId) ?? null)
    : null;

  const recipes = useMemo(() => {
    if (!selected) {
      return { howToGet: [], usedIn: [] };
    }
    const tagRefs = selected.tags.map((tag) => `#${tag}`);
    const howToGet: RecipeEntry[] = [];
    const usedIn: RecipeEntry[] = [];
    for (const recipe of items.recipes) {
      if (recipe.outputs.some((output) => output.item === selected.id)) {
        howToGet.push(recipe);
      }
      if (
        recipe.ingredients.some(
          (ingredient) => ingredient === selected.id || tagRefs.includes(ingredient),
        )
      ) {
        usedIn.push(recipe);
      }
    }
    return { howToGet, usedIn };
  }, [items.recipes, selected]);

  if (!items.available) {
    return (
      <div className="items-tab">
        <div className="empty-panel">
          <h3>
            {items.error
              ? (items.errorKind ? ERROR_TITLES[items.errorKind] : "Ошибка индекса")
              : "Индекс предметов не найден"}
          </h3>
          {items.error ? (
            <>
              <p className="error-text">{items.error}</p>
              {items.sourcePath && (
                <p className="muted mono wrap">{items.sourcePath}</p>
              )}
              {items.errorKind === "unsupportedVersion" && (
                <p>
                  Обновите export-мод FixPack до актуальной версии и выполните{" "}
                  <code>/fixpack export</code> заново.
                </p>
              )}
            </>
          ) : (
            <p>
              Установите export-мод FixPack в инстанс, выполните команду{" "}
              <code>/fixpack export</code> в игре — он создаст файл{" "}
              <code>fixpack-index.json</code> в корне инстанса. После этого откройте
              сборку в FixPack заново.
            </p>
          )}
          <button type="button" className="btn" onClick={onPickIndex}>
            Выбрать файл индекса
          </button>
          {items.functionalOverlaps.length > 0 && (
            <p className="muted">
              Повторы функционала найдено: {items.functionalOverlaps.length} — они доступны
              на вкладке «Повторы» и работают без индекса.
            </p>
          )}
        </div>
      </div>
    );
  }

  const shown = filtered.slice(0, limit);

  return (
    <div className="items-tab">
      {items.versionWarning && (
        <div className="items-warning" role="status">
          {items.versionWarning}
        </div>
      )}
      <div className="items-summary">
        <span>
          {items.itemsCount} {plural(items.itemsCount, "предмет", "предмета", "предметов")}
        </span>
        <span>
          {items.recipesCount} {plural(items.recipesCount, "рецепт", "рецепта", "рецептов")}
        </span>
        <span>Модов: {items.modsCount}</span>
        {items.minecraftVersion && <span>Minecraft {items.minecraftVersion}</span>}
        {items.generatedAt && (
          <span title={items.generatedAt}>
            Индекс от {items.generatedAt.slice(0, 16).replace("T", " ")}
          </span>
        )}
        {items.sourcePath && (
          <span className="muted mono" title={items.sourcePath}>
            {items.sourcePath}
          </span>
        )}
      </div>
      <div className="mods-toolbar">
        <input
          className="search-input"
          type="search"
          placeholder="Поиск по названию, ID, тегу или вкладке…"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <select
          className="select-input"
          aria-label="Фильтр по моду"
          value={modFilter}
          onChange={(event) => setModFilter(event.target.value)}
        >
          <option value="">Все моды</option>
          {modIds.map((modId) => (
            <option key={modId} value={modId}>
              {modId}
            </option>
          ))}
        </select>
        <select
          className="select-input"
          aria-label="Фильтр по тегу"
          value={tagFilter}
          onChange={(event) => setTagFilter(event.target.value)}
        >
          <option value="">Все теги</option>
          {tagIds.map((tag) => (
            <option key={tag} value={tag}>
              #{tag}
            </option>
          ))}
        </select>
        {tabIds.length > 0 && (
          <select
            className="select-input"
            aria-label="Фильтр по творческой вкладке"
            value={tabFilter}
            onChange={(event) => setTabFilter(event.target.value)}
          >
            <option value="">Все вкладки</option>
            {tabIds.map((tab) => (
              <option key={tab} value={tab}>
                {tab}
              </option>
            ))}
          </select>
        )}
        <button type="button" className="btn" onClick={onPickIndex}>
          Другой индекс
        </button>
      </div>
      <div className={`items-layout ${selected ? "with-card" : ""}`}>
        <div className="items-list">
          {filtered.length === 0 ? (
            <div className="empty-state">Ничего не найдено.</div>
          ) : (
            <>
              {filtered.length > MAX_ROWS && (
                <div className="list-note">
                  {limit < filtered.length
                    ? `Показано ${shown.length} из ${filtered.length} — уточните поиск или выберите мод.`
                    : `Показано ${shown.length} из ${filtered.length}.`}
                </div>
              )}
              <div className="table-wrap">
                <table className="mods-table">
                  <thead>
                    <tr>
                      <th>Предмет</th>
                      <th>ID</th>
                      <th>Мод</th>
                    </tr>
                  </thead>
                  <tbody>
                    {shown.map((item) => (
                      <tr
                        key={item.id}
                        className={selectedId === item.id ? "selected" : ""}
                        tabIndex={0}
                        onClick={() => setSelectedId(item.id)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" || event.key === " ") {
                            event.preventDefault();
                            setSelectedId(item.id);
                          }
                        }}
                      >
                        <td>{item.name}</td>
                        <td className="mono">{item.id}</td>
                        <td className="mono">{item.modId}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
              {shown.length < filtered.length && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => setLimit((value) => value + MAX_ROWS)}
                >
                  Показать ещё
                </button>
              )}
            </>
          )}
        </div>
        {selected && (
          <ItemCard
            item={selected}
            howToGet={recipes.howToGet}
            usedIn={recipes.usedIn}
            modKey={modKeysById.get(selected.modId) ?? null}
            onClose={() => setSelectedId(null)}
            onSelectMod={onSelectMod}
          />
        )}
      </div>
    </div>
  );
}

interface ItemCardProps {
  item: ItemEntry;
  howToGet: RecipeEntry[];
  usedIn: RecipeEntry[];
  modKey: string | null;
  onClose: () => void;
  onSelectMod: (key: string) => void;
}

function ItemCard({
  item,
  howToGet,
  usedIn,
  modKey,
  onClose,
  onSelectMod,
}: ItemCardProps) {
  return (
    <aside className="item-card">
      <div className="item-card-header">
        <div>
          <h3>{item.name}</h3>
          <div className="mono muted">{item.id}</div>
        </div>
        <button type="button" className="icon-button" onClick={onClose} aria-label="Закрыть">
          ×
        </button>
      </div>
      <div className="detail-row">
        <span>Мод</span>
        <span>
          <span className="mono">{item.modId}</span>
          {modKey && (
            <button
              type="button"
              className="link-button"
              onClick={() => onSelectMod(modKey)}
            >
              открыть в карточке мода
            </button>
          )}
        </span>
      </div>
      {item.creativeTab && (
        <div className="detail-row">
          <span>Творческая вкладка</span>
          <span className="mono">{item.creativeTab}</span>
        </div>
      )}
      {item.tags.length > 0 && (
        <div className="item-section">
          <h4>Теги</h4>
          <div className="tag-list">
            {item.tags.map((tag) => (
              <span key={tag} className="chip mono">
                #{tag}
              </span>
            ))}
          </div>
        </div>
      )}
      <RecipeSection title="Как получить" recipes={howToGet} />
      <RecipeSection title="Где используется" recipes={usedIn} />
    </aside>
  );
}

function RecipeSection({ title, recipes }: { title: string; recipes: RecipeEntry[] }) {
  return (
    <div className="item-section">
      <h4>
        {title} <span className="muted">({recipes.length})</span>
      </h4>
      {recipes.length === 0 ? (
        <div className="muted">Нет данных в индексе.</div>
      ) : (
        <ul className="recipe-list">
          {recipes.slice(0, 50).map((recipe) => (
            <li key={recipe.id}>
              <div className="mono">{recipe.id}</div>
              <div className="muted">{recipe.recipeType}</div>
              <div className="recipe-line">
                {recipe.outputs.length > 0 && (
                  <span>
                    Выход:{" "}
                    {recipe.outputs
                      .map((stack) => `${stack.item} ×${stack.count}`)
                      .join(", ")}
                  </span>
                )}
                {recipe.ingredients.length > 0 && (
                  <span>Ингредиенты: {recipe.ingredients.join(", ")}</span>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
