/**
 * Wire types mirroring `fixpack-core` serde output (camelCase). Keep this file
 * in sync whenever a Rust struct/enum is renamed or gains a field.
 */

export type LoaderKind = "fabric" | "forge" | "neoforge" | "unknown";

export type PackFormat =
  | "instance"
  | "modsDirectory"
  | "modrinthPack"
  | "curseForgeZip"
  | "unknown";

export type DependencyKind = "required" | "optional" | "incompatible" | "discouraged";

export type Severity = "error" | "warning";

export type ModStatus = "ok" | "warning" | "error";

export type IssueKind =
  | "missingDependency"
  | "versionMismatch"
  | "incompatible"
  | "discouraged"
  | "duplicateModId"
  | "loaderMismatch"
  | "unidentifiedJar"
  | "unreadableJar";

export interface PackInfo {
  name: string;
  format: PackFormat;
  loader: LoaderKind;
  loaderVersion: string | null;
  minecraftVersion: string | null;
  sourcePath: string;
}

export interface BundledProvider {
  modId: string;
  version: string;
}

export interface DependencyView {
  modId: string;
  kind: DependencyKind;
  versionRange: string;
  target: string | null;
  /** `null` = the check was not performed (builtin without version, unparsed range). */
  satisfied: boolean | null;
  builtin: boolean;
  bundled: BundledProvider | null;
}

export interface ModNode {
  /** Unique node key `fileName#index`, also used for duplicate modIds. */
  key: string;
  modId: string;
  name: string;
  version: string;
  description: string | null;
  authors: string[];
  loader: LoaderKind;
  environment: string | null;
  fileName: string;
  provides: string[];
  status: ModStatus;
  dependencies: DependencyView[];
}

export interface ModEdge {
  from: string;
  to: string;
  kind: DependencyKind;
  versionRange: string;
  satisfied: boolean | null;
}

export interface Issue {
  severity: Severity;
  kind: IssueKind;
  message: string;
  modKeys: string[];
}

export interface Summary {
  modsCount: number;
  edgesCount: number;
  errorsCount: number;
  warningsCount: number;
}

export interface ItemEntry {
  id: string;
  name: string;
  modId: string;
  tags: string[];
  creativeTab?: string;
}

export interface ItemStackEntry {
  item: string;
  count: number;
}

export interface RecipeEntry {
  id: string;
  recipeType: string;
  modId: string;
  outputs: ItemStackEntry[];
  ingredients: string[];
}

export interface ItemRef {
  id: string;
  modId: string;
  name: string;
}

export interface DuplicateItemGroup {
  name: string;
  items: ItemRef[];
}

export interface DuplicateRecipeGroup {
  outputs: ItemStackEntry[];
  ingredients: string[];
  recipeIds: string[];
  modIds: string[];
}

export interface ModRef {
  key: string;
  modId: string;
  name: string;
}

export type OverlapConfidence = "high" | "medium" | "low";

export type ReviewVerdict = "same_function" | "different" | "compatible_addition";

export type VerdictSource = "ai" | "user";

/** Verdict attached to a candidate from a review file or a user decision. */
export interface AiVerdict {
  verdict: ReviewVerdict;
  reason: string;
  confidence: OverlapConfidence | null;
  category: string | null;
  source: VerdictSource;
}

/** Pair proposed by AI in `suggestedPairs`, not necessarily found by rules/Jaccard. */
export interface SuggestedOverlap {
  mods: ModRef[];
  verdict: ReviewVerdict;
  confidence: OverlapConfidence;
  reason: string;
  recommendation: string;
  category: string | null;
}

export type ItemIndexErrorKind = "io" | "parse" | "unsupportedVersion";

export interface FunctionalOverlap {
  category: string;
  label: string;
  confidence: OverlapConfidence;
  mods: ModRef[];
  reason: string;
  recommendation: string;
  ai: AiVerdict | null;
}

export interface IndexSimilarity {
  mods: ModRef[];
  confidence: OverlapConfidence;
  score: number;
  sharedTags: string[];
  sharedItemTokens: string[];
  sharedRecipeTokens: string[];
  reason: string;
  recommendation: string;
  ai: AiVerdict | null;
}

/**
 * Item index status and derived views. `available: false` means the index is
 * missing or broken; `functionalOverlaps` are still computed from mod metadata.
 */
export interface ItemIndexView {
  available: boolean;
  sourcePath: string | null;
  error: string | null;
  errorKind: ItemIndexErrorKind | null;
  versionWarning: string | null;
  formatVersion: number | null;
  minecraftVersion: string | null;
  loader: string | null;
  loaderVersion: string | null;
  generatedAt: string | null;
  itemsCount: number;
  recipesCount: number;
  modsCount: number;
  items: ItemEntry[];
  recipes: RecipeEntry[];
  duplicateItems: DuplicateItemGroup[];
  duplicateRecipes: DuplicateRecipeGroup[];
  functionalOverlaps: FunctionalOverlap[];
  indexSimilarities: IndexSimilarity[];
  suggestedOverlaps: SuggestedOverlap[];
  reviewWarnings: string[];
}

export interface McpServerStatus {
  running: boolean;
  starting: boolean;
  address: string | null;
  packPath: string | null;
  indexPath: string | null;
  binaryPath: string | null;
  cacheDir: string | null;
  error: string | null;
}

/** Root payload returned by the `analyze_pack` command. */
export interface PackAnalysis {
  pack: PackInfo;
  mods: ModNode[];
  edges: ModEdge[];
  issues: Issue[];
  summary: Summary;
  items: ItemIndexView;
}

// ---------------------------------------------------------------------------
// FTB Quests book (mirrors `domain::quest`, serde camelCase)
// ---------------------------------------------------------------------------

/** 16-digit hex object id (`%016X`); serde transparent string. */
export type HexId = string;

export interface QuestRef {
  target: HexId | null;
  raw: string;
}

export interface GroupRef {
  target: HexId | null;
  raw: string;
}

export interface TableRef {
  /** NBT long, передаётся строкой для сохранения точности i64 в JS. */
  id: string | null;
  raw: string;
}

/** Externally tagged SNBT value as serialized by serde. */
export type RawTag =
  | { string: string }
  | { byte: number }
  | { short: number }
  | { int: number }
  | { long: string }
  | { float: number }
  | { double: number }
  | { byteArray: number[] }
  | { intArray: number[] }
  | { longArray: string[] }
  | { list: RawTag[] }
  | { compound: RawCompound }
  | { comment: string }
  | "end";

/** Ordered compound entry: field or preserved comment. */
export type RawEntry =
  | { field: { key: string; value: RawTag } }
  | { comment: string };

/** Ordered SNBT compound (Vec of entries, order preserved). */
export interface RawCompound {
  entries: RawEntry[];
}

export type QuestText = { inline: string[] } | { langKey: string };

export type LangValue = { string: string } | { list: string[] };

export type LangEntry =
  | { comment: string }
  | { field: { key: string; value: LangValue } };

export interface LangRawList {
  key: string;
  items: RawTag[];
}

export interface LangFile {
  locale: string;
  entries: LangEntry[];
  rawLists?: LangRawList[];
}

export type QuestTextField = "title" | "subtitle" | "description";

export type ItemStackValue =
  | { id: string }
  | {
      legacyCompound: {
        id: string;
        count: number | null;
        tag: RawTag | null;
      };
    }
  | {
      components: {
        id: string;
        count: number | null;
        components: RawTag | null;
      };
    };

export interface ItemTaskFields {
  item: ItemStackValue | null;
  /** NBT long, передаётся строкой для сохранения точности i64 в JS. */
  count: string | null;
  consumeItems: boolean | null;
  onlyFromCrafting: boolean | null;
  matchNbt: boolean | null;
  weakNbtMatch: boolean | null;
  matchComponents: string | null;
  taskScreenOnly: boolean | null;
}

export type QuestTaskKind =
  | "item"
  | "custom"
  | "xp"
  | "dimension"
  | "stat"
  | "kill"
  | "location"
  | "checkmark"
  | "advancement"
  | "observation"
  | "biome"
  | "structure"
  | "gamestage"
  | "fluid"
  | "interaction"
  | "forge_energy"
  | "tech_reborn_energy"
  | { unknown: string };

export interface QuestTask {
  id: HexId;
  kind: QuestTaskKind;
  optionalTask: boolean | null;
  item: ItemTaskFields | null;
  /** NBT long, строка для сохранения точности i64 в JS. */
  value: string | null;
  points: boolean | null;
  entity: string | null;
  dimension: string | null;
  stat: string | null;
  advancement: string | null;
  criterion: string | null;
  biome: string | null;
  structure: string | null;
  stage: string | null;
  raw: RawCompound;
}

export type QuestRewardKind =
  | "item"
  | "choice"
  | "all_table"
  | "random"
  | "loot"
  | "command"
  | "custom"
  | "xp"
  | "xp_levels"
  | "advancement"
  | "toast"
  | "gamestage"
  | "currency"
  | { unknown: string };

export interface QuestReward {
  id: HexId;
  kind: QuestRewardKind;
  item: ItemStackValue | null;
  count: string | null;
  randomBonus: string | null;
  xp: string | null;
  tableId: TableRef | null;
  command: string | null;
  weight: number | null;
  teamReward: boolean | null;
  auto: string | null;
  excludeFromClaimAll: boolean | null;
  ignoreRewardBlocking: boolean | null;
  disableRewardScreenBlur: boolean | null;
  /** NBT long (`xp_levels`), строка для сохранения точности i64 в JS. */
  xpLevels: string | null;
  description: string | null;
  stage: string | null;
  stageRemove: boolean | null;
  advancement: string | null;
  criterion: string | null;
  raw: RawCompound;
}

export interface Quest {
  id: HexId;
  x: number;
  y: number;
  shape: string | null;
  title: QuestText | null;
  subtitle: QuestText | null;
  description: QuestText | null;
  icon: ItemStackValue | null;
  guidePage: string | null;
  disableRecipeMod: boolean | null;
  hideDependencyLines: boolean | null;
  hideDependentLines: boolean | null;
  minRequiredDependencies: number | null;
  dependencies: QuestRef[];
  dependencyRequirement: string | null;
  hideUntilDepsVisible: boolean | null;
  hideUntilDepsComplete: boolean | null;
  hideTextUntilComplete: boolean | null;
  size: number | null;
  iconScale: number | null;
  optional: boolean | null;
  minWidth: number | null;
  canRepeat: boolean | null;
  invisible: boolean | null;
  invisibleUntilTasks: number | null;
  ignoreRewardBlocking: boolean | null;
  progressionMode: string | null;
  hideDetailsUntilStartable: boolean | null;
  requireSequentialTasks: boolean | null;
  maxCompletableDependents: number | null;
  hideLockIcon: boolean | null;
  repeatCooldown: number | null;
  tasks: QuestTask[];
  rewards: QuestReward[];
  raw: RawCompound;
}

export interface QuestLink {
  id: HexId;
  linkedQuest: QuestRef;
  raw: RawCompound;
}

export interface ChapterImage {
  id: HexId | null;
  image: string | null;
  x: number | null;
  y: number | null;
  width: number | null;
  height: number | null;
  raw: RawCompound;
}

export interface Chapter {
  id: HexId;
  filename: string;
  group: GroupRef;
  orderIndex: number;
  title: QuestText | null;
  subtitle: QuestText | null;
  icon: ItemStackValue | null;
  alwaysInvisible: boolean | null;
  defaultQuestShape: string | null;
  defaultQuestSize: number | null;
  defaultHideDependencyLines: boolean | null;
  images: ChapterImage[];
  defaultMinWidth: number | null;
  progressionMode: string | null;
  consumeItems: boolean | null;
  hideQuestDetailsUntilStartable: boolean | null;
  hideQuestUntilDepsVisible: boolean | null;
  hideQuestUntilDepsComplete: boolean | null;
  defaultRepeatableQuest: boolean | null;
  requireSequentialTasks: boolean | null;
  autofocusId: QuestRef | null;
  quests: Quest[];
  questLinks: QuestLink[];
  raw: RawCompound;
}

export interface ChapterGroup {
  id: HexId;
  title: QuestText | null;
  raw: RawCompound;
}

export interface RewardTeamByTypeEntry {
  rewardType: string;
  teamReward: boolean;
}

export interface QuestDefaults {
  defaultRewardTeam: boolean | null;
  defaultConsumeItems: boolean | null;
  defaultAutoclaimRewards: string | null;
  defaultQuestShape: string | null;
  defaultQuestDisableJei: boolean | null;
  emergencyItems: RawTag[] | null;
  emergencyItemsCooldown: number | null;
  dropLootCrates: boolean | null;
  lootCrateNoDrop: RawCompound | null;
  disableGui: boolean | null;
  gridScale: number | null;
  pauseGame: boolean | null;
  lockMessage: string | null;
  progressionMode: string | null;
  detectionDelay: number | null;
  dropBookOnDeath: boolean | null;
  showLockIcons: boolean | null;
  hideExcludedQuests: boolean | null;
  defaultRewardTeamByType: RewardTeamByTypeEntry[] | null;
  fallbackLocale: string | null;
  verifyOnLoad: boolean | null;
  suppressAllAutoclaiming: boolean | null;
  presets: RawTag | null;
  preset: string | null;
}

export type QuestBookProfile = "legacy" | "modern";

export interface RewardTableEntry {
  id: HexId | null;
  kind: QuestRewardKind;
  item: ItemStackValue | null;
  count: string | null;
  randomBonus: string | null;
  xp: string | null;
  tableId: TableRef | null;
  command: string | null;
  weight: number | null;
  teamReward: boolean | null;
  auto: string | null;
  excludeFromClaimAll: boolean | null;
  ignoreRewardBlocking: boolean | null;
  disableRewardScreenBlur: boolean | null;
  raw: RawCompound;
}

export interface EntityWeight {
  passive: number | null;
  monster: number | null;
  boss: number | null;
  raw: RawCompound;
}

export interface LootCrate {
  stringId: string | null;
  itemName: string | null;
  color: number | null;
  glow: boolean | null;
  drops: EntityWeight | null;
  raw: RawCompound;
}

export interface RewardTable {
  id: HexId;
  filename: string;
  orderIndex: number | null;
  emptyWeight: number | null;
  lootSize: number | null;
  hideTooltip: boolean | null;
  useTitle: boolean | null;
  rewards: RewardTableEntry[];
  lootCrate: LootCrate | null;
  lootTableId: string | null;
  raw: RawCompound;
}

export interface QuestBook {
  version: number;
  profile: QuestBookProfile;
  defaults: QuestDefaults;
  chapterGroups: ChapterGroup[];
  chapters: Chapter[];
  rewardTables: RewardTable[];
  translations: LangFile[];
  raw: RawCompound;
}

// ---------------------------------------------------------------------------
// Quest book import/save metadata (mirrors `adapters::quest_book`)
// ---------------------------------------------------------------------------

export type LangLayout = "none" | "flat" | "split" | "mixed";

export type UnsupportedBookReason =
  | { layout: string }
  | { version: string };

export interface FileSnapshot {
  relativePath: string;
  mtimeSecs: number;
  mtimeNanos: number;
  sha1: string;
}

export interface QuestBookMetadata {
  profile: QuestBookProfile;
  langLayout: LangLayout;
  fileSnapshots: FileSnapshot[];
  unsupported: UnsupportedBookReason | null;
  readOnly: boolean;
  minecraftVersion: string | null;
  questsDir: string;
}

export interface LoadedQuestBook {
  book: QuestBook;
  metadata: QuestBookMetadata;
}

export interface QuestSavePreview {
  changedFiles: string[];
  addedFiles: string[];
  removedFiles: string[];
  conflicts: string[];
}

export interface QuestSaveResult {
  backupPath: string | null;
  changedFiles: string[];
  removedFiles: string[];
  reimported: LoadedQuestBook;
  /** Результат повторной валидации перечитанной книги (без индекса). */
  issues: QuestIssue[];
}

export interface QuestBackupInfo {
  id: string;
  path: string;
  filesCount: number;
}

// ---------------------------------------------------------------------------
// Quest book validation (mirrors `domain::quest::validate`)
// ---------------------------------------------------------------------------

export type QuestSeverity = "error" | "warning" | "info";

export type QuestIssueKind =
  | "brokenReference"
  | "duplicateId"
  | "dependencyCycle"
  | "selfDependency"
  | "unreachableQuest"
  | "blockedQuest"
  | "missingTasks"
  | "emptyRewards"
  | "zeroCount"
  | "missingItem"
  | "duplicateTitle"
  | "missingDescription"
  | "missingRequiredField"
  | "overlappingCoordinates"
  | "indexError";

export interface QuestIssue {
  severity: QuestSeverity;
  kind: QuestIssueKind;
  message: string;
  questId: HexId | null;
  chapterId: HexId | null;
  chapterFilename: string | null;
}


// ---------------------------------------------------------------------------
// Static performance analysis (mirrors `domain::performance`)
// ---------------------------------------------------------------------------

export type PerformancePriority = "high" | "medium" | "low";

export type PerformanceCategory = "rendering" | "mods" | "config" | "shaders";

export interface ClientConfigSnapshot {
  renderDistance: number | null;
  simulationDistance: number | null;
  graphics: string | null;
  particles: string | null;
  entityShadows: boolean | null;
  vsync: boolean | null;
  maxFps: number | null;
  mipmapLevels: number | null;
  biomeBlendRadius: number | null;
  clouds: string | null;
  ambientOcclusion: number | null;
  shaderPacks: string[];
}

export interface PerformanceRule {
  id: string;
  category: PerformanceCategory;
  priority: PerformancePriority;
  title: string;
}

export interface PerformanceFinding {
  ruleId: string;
  category: PerformanceCategory;
  priority: PerformancePriority;
  message: string;
  currentValue: string | null;
  suggestedValue: string | null;
  modIds: string[];
}

export interface PerformanceReport {
  config: ClientConfigSnapshot;
  findings: PerformanceFinding[];
  configWarnings?: string[];
}

// ---------------------------------------------------------------------------
// Spark JSON profiles (mirrors `domain::spark`)
// ---------------------------------------------------------------------------

export type SparkPlatformType =
  | "server"
  | "client"
  | "proxy"
  | "application"
  | "unknown";

export interface SparkPlatform {
  platformType: SparkPlatformType;
  name: string | null;
  version: string | null;
  minecraftVersion: string | null;
  sparkVersion: number | null;
  brand: string | null;
}

export interface SparkTps {
  last1m: number | null;
  last5m: number | null;
  last15m: number | null;
}

export interface SparkMsptStats {
  mean: number | null;
  max: number | null;
  min: number | null;
  median: number | null;
  percentile95: number | null;
}

export interface SparkMspt {
  last1m: SparkMsptStats | null;
  last5m: SparkMsptStats | null;
}

export interface SparkMemory {
  heapUsed: number | null;
  heapMax: number | null;
}

export interface SparkWindow {
  window: number;
  ticks: number | null;
  tps: number | null;
  msptMedian: number | null;
  msptMax: number | null;
  cpuProcess: number | null;
  cpuSystem: number | null;
  durationMs: number | null;
}

export interface SparkThreadSummary {
  name: string;
  totalMs: number;
}

export type HotspotSource =
  | { mod: { id: string; label: string } }
  | "vanilla"
  | "loader"
  | "system"
  | "unknown";

export interface Hotspot {
  className: string;
  methodName: string;
  lineNumber: number | null;
  source: HotspotSource;
  selfMs: number;
  totalMs: number;
  percent: number;
}

export interface ModShare {
  sourceId: string;
  name: string | null;
  totalSelfMs: number;
  percent: number;
}

export interface SparkProfileSummary {
  platform: SparkPlatform;
  startTime: number | null;
  endTime: number | null;
  durationMs: number | null;
  interval: number | null;
  numberOfTicks: number | null;
  tps: SparkTps | null;
  mspt: SparkMspt | null;
  memory: SparkMemory | null;
  threads: SparkThreadSummary[];
  windows: SparkWindow[];
  hotspots: Hotspot[];
  modShare: ModShare[];
  correlatedMods: string[];
}


// ---------------------------------------------------------------------------
// Pack installation (M4.3, mirrors `domain::pack` / download progress DTO)
// ---------------------------------------------------------------------------

export type DownloadProgressKind =
  | "started"
  | "cached"
  | "downloaded"
  | "failed"
  | "cancelled";

export interface DownloadProgress {
  kind: DownloadProgressKind;
  path: string;
  completedFiles: number;
  totalFiles: number;
  downloadedBytes: number;
  totalBytes: number | null;
  error: string | null;
}

export type FileDownloadOutcome =
  | { status: "downloaded"; path: string; bytes: number }
  | { status: "cached"; path: string }
  | { status: "skippedUnsupported"; path: string }
  | { status: "failed"; path: string; reason: string }
  | { status: "cancelled"; path: string };

export type CurseForgeFileStatus =
  | "downloaded"
  | "cached"
  | "failed"
  | "cancelled";

export interface CurseForgeDownloadFile {
  projectId: number;
  fileId: number;
  path: string;
  optional: boolean;
  status: CurseForgeFileStatus;
  bytes?: number;
  reason?: string;
}

/** Untagged serde union: CurseForge entries carry `projectId`. */
export type InstalledFileOutcome = CurseForgeDownloadFile | FileDownloadOutcome;

export interface InstalledPackReport {
  packName: string;
  packVersion: string;
  instancePath: string;
  files: InstalledFileOutcome[];
  downloaded: number;
  cached: number;
  skippedUnsupported: number;
  failed: number;
  cancelled: number;
  optional: number;
  total: number;
  overridesFiles: number;
  overridesBytes: number;
}
