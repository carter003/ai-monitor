use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub db_path: PathBuf,
    pub repo_path: PathBuf,
}

impl Config {
    pub fn resolve(db_override: Option<PathBuf>, repo_override: Option<PathBuf>) -> Self {
        let project_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

        let db_path = db_override
            .or_else(|| std::env::var_os("RTASK_DB").map(PathBuf::from))
            .unwrap_or_else(|| project_dir.join("data").join("tasks.db"));

        let repo_path = repo_override
            .or_else(|| std::env::var_os("RTASK_REPO").map(PathBuf::from))
            .unwrap_or_else(|| {
                // ai-monitor/rtask -> ai-monitor -> project -> erp-1123
                project_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .map(|p| p.join("erp-1123"))
                    .unwrap_or_else(|| PathBuf::from("/home/carter003/project/erp-1123"))
            });

        Self { db_path, repo_path }
    }
}
