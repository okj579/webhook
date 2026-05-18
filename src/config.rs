use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct HookConfig {
    pub secret: String,
    #[serde(default)]
    pub validate: Validate,
    pub command: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct Validate {
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub payload: HashMap<String, String>,
}

pub type HookMap = Arc<HashMap<String, HookConfig>>;

pub fn load_hooks(config_dir: &Path) -> anyhow::Result<HookMap> {
    let mut hooks = HashMap::new();

    let entries = std::fs::read_dir(config_dir)
        .map_err(|e| anyhow::anyhow!("cannot read config dir {:?}: {}", config_dir, e))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();

        if !path.is_file() {
            continue;
        }

        let Some(ext) = path.extension() else { continue };
        if ext != "yaml" && ext != "yml" {
            continue;
        }

        let hook_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow::anyhow!("invalid filename: {:?}", path))?
            .to_string();

        let content = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("cannot read {:?}: {}", path, e))?;

        let config: HookConfig = serde_yml::from_str(&content)
            .map_err(|e| anyhow::anyhow!("invalid config in {:?}: {}", path, e))?;

        tracing::info!("loaded hook: {}", hook_id);
        hooks.insert(hook_id, config);
    }

    if hooks.is_empty() {
        tracing::warn!("no hook configs found in {:?}", config_dir);
    }

    Ok(Arc::new(hooks))
}
