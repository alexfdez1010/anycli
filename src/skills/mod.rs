pub mod manager;
pub mod parser;
pub mod scanner;
pub mod search;
pub mod validator;

pub use manager::{
    SkillAddResult, SkillRemoveResult, SkillResourceContent, SkillSyncReport,
    SkillSyncTargetResult, SkillsManager,
};
pub use parser::parse_skill_dir;
pub use scanner::{resolve_effective_skill_roots, scan_skill_roots};
pub use search::{
    compute_skills_fingerprint, load_or_build_skill_index, rebuild_index, search_loaded_index,
    search_skills,
};
pub use validator::validate_skill_dir;
