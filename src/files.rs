use std::path::{Path, PathBuf};

use crate::store::{self, Store};

pub fn path_of(file: &str) -> PathBuf {
    store::attachments_dir().join(file)
}

pub fn copy_in(source: &Path) -> std::io::Result<(String, i64)> {
    let dir = store::attachments_dir();
    std::fs::create_dir_all(&dir)?;
    let extension = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let file = format!("{}{extension}", uuid::Uuid::new_v4());
    let size = std::fs::copy(source, dir.join(&file))?;
    Ok((file, i64::try_from(size).unwrap_or(i64::MAX)))
}

pub fn remove(file: &str) {
    if let Err(err) = std::fs::remove_file(path_of(file))
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("Could not remove {file}: {err}");
    }
}

/// Deleted tasks keep their files for undo; these go once no row names them.
pub fn prune(store: &Store) {
    let Ok(kept) = store.attachment_files() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(store::attachments_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !kept.contains(&name) {
            remove(&name);
        }
    }
}
