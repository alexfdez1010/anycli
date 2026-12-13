export {
  collectSkillResources,
  countLines,
  extractFrontmatterBlock,
  extractMarkdownHeadings,
  isPathInsideRoot,
  parseSkillDir,
  parseSkillMarkdown,
  parseYamlObject,
  type FrontmatterExtractResult,
  type ParsedSkillMarkdown,
} from "./parser.js";

export {
  resolveEffectiveSkillRoots,
  scanSkillRoots,
} from "./scanner.js";

export {
  computeSkillRootsFingerprint,
  loadOrBuildSkillIndex,
  matchesSourceFilter,
  searchSkillDocuments,
  searchSkills,
  tokenize,
  type SearchSkillsOptions,
} from "./search.js";

export { validateSkillDir } from "./validator.js";

export {
  SkillsManager,
  type GlobalSyncAgent,
  type SyncedSkillEntry,
} from "./manager.js";
