use std::path::Path;
use wf_store::RunDir;

/// # Errors
/// Reports inaccessible or malformed run directories.
pub fn list_runs(root: &Path) -> Result<Vec<RunDir>, String> {
    let path = root.join("runs");
    if !path.exists() {
        return Ok(vec![]);
    }
    let mut runs = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid run directory name")?;
        if name.starts_with("cleaning-") {
            continue;
        }
        let dir = RunDir::open(root, &name).map_err(|e| e.to_string())?;
        if dir.state_path().is_file() {
            runs.push(dir);
        }
    }
    runs.sort_by(|a, b| b.path().cmp(a.path()));
    Ok(runs)
}
/// # Errors
/// Reports a missing run or invalid run id.
pub fn select_run(root: &Path, id: Option<&str>) -> Result<RunDir, String> {
    if let Some(id) = id {
        let dir = RunDir::open(root, id).map_err(|e| e.to_string())?;
        if !dir.state_path().is_file() {
            return Err(format!("run not found: {id}"));
        }
        Ok(dir)
    } else {
        list_runs(root)?
            .into_iter()
            .next()
            .ok_or_else(|| "no runs found".into())
    }
}
