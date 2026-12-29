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
