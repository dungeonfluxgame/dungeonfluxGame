//! Dev-mode root-jailed Lua script CRUD helpers with atomic write and rollback on reload failure.

use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::types::{LuaScriptDocument, LuaScriptSummary, RoleplayLuaError};

/// Maximum permitted size in bytes of a `.lua` script managed via dev-mode CRUD (256 KiB).
pub(crate) const MAX_CRUD_SCRIPT_BYTES: usize = 256 * 1024;
/// Maximum filename length for a top-level `.lua` script.
const MAX_SCRIPT_NAME_BYTES: usize = 128;
/// Protected core entrypoint that may never be deleted via dev-mode CRUD.
const CORE_ENTRYPOINT_FILE: &str = "director.lua";

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Backup handle created before mutating a script on disk so failed reloads can roll back cleanly.
pub(crate) struct ScriptBackup {
    canonical_root: PathBuf,
    target: PathBuf,
    name: String,
    previous_bytes: Option<Vec<u8>>,
}

impl ScriptBackup {
    /// Restores the script file to its exact prior bytes, or removes it if it was newly created.
    pub(crate) fn rollback(&self) -> Result<(), RoleplayLuaError> {
        match &self.previous_bytes {
            Some(previous) => {
                write_bytes_atomically(&self.canonical_root, &self.target, &self.name, previous)
            }
            None => match fs::remove_file(&self.target) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
                Err(err) => Err(RoleplayLuaError::Io(format!(
                    "failed to remove newly created script '{}' during rollback: {err}",
                    self.name
                ))),
            },
        }
    }
}

/// Validates a top-level relative `.lua` script filename, rejecting path traversal, separators,
/// drive prefixes, null bytes, and non-`.lua` extensions.
pub(crate) fn validate_script_filename(name: &str) -> Result<&str, RoleplayLuaError> {
    if name.is_empty() {
        return Err(RoleplayLuaError::InvalidScript(
            "script name must not be empty".to_owned(),
        ));
    }
    if name.contains('\0')
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
    {
        return Err(RoleplayLuaError::PathEscape(format!(
            "script name '{name}' contains disallowed path traversal or separator characters"
        )));
    }
    if name.len() > MAX_SCRIPT_NAME_BYTES {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "script name '{name}' exceeds {MAX_SCRIPT_NAME_BYTES} bytes"
        )));
    }
    let Some(stem) = name.strip_suffix(".lua") else {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "script name '{name}' must end with '.lua'"
        )));
    };
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "script name '{name}' must contain only ASCII letters, digits, '_' or '-' before '.lua'"
        )));
    }
    Ok(name)
}

/// Lists all top-level regular `.lua` script files inside `scripts_dir`, sorted by filename.
pub(crate) fn list_scripts(scripts_dir: &Path) -> Result<Vec<LuaScriptSummary>, RoleplayLuaError> {
    let canonical_root = canonical_scripts_root(scripts_dir)?;
    let entries = fs::read_dir(&canonical_root).map_err(|err| {
        RoleplayLuaError::Io(format!(
            "failed to read scripts_dir '{}': {err}",
            canonical_root.display()
        ))
    })?;

    let mut scripts = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                return Err(RoleplayLuaError::Io(format!(
                    "failed to iterate scripts_dir '{}': {err}",
                    canonical_root.display()
                )));
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if validate_script_filename(&name).is_err() {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = sym_meta.file_type();
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        scripts.push(LuaScriptSummary {
            name,
            bytes: sym_meta.len(),
            modified_ms: modified_epoch_ms(&sym_meta),
        });
    }
    scripts.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(scripts)
}

/// Reads a single validated top-level `.lua` script inside `scripts_dir`.
pub(crate) fn read_script(
    scripts_dir: &Path,
    name: &str,
) -> Result<LuaScriptDocument, RoleplayLuaError> {
    let valid_name = validate_script_filename(name)?;
    let canonical_root = canonical_scripts_root(scripts_dir)?;
    let (target, sym_meta) = resolve_existing_script(&canonical_root, valid_name)?;
    if sym_meta.len() as usize > MAX_CRUD_SCRIPT_BYTES {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "script '{valid_name}' exceeds maximum size ({MAX_CRUD_SCRIPT_BYTES} bytes)"
        )));
    }
    let content = fs::read_to_string(&target).map_err(|err| {
        RoleplayLuaError::Io(format!("failed to read script '{valid_name}': {err}"))
    })?;
    Ok(LuaScriptDocument {
        name: valid_name.to_owned(),
        bytes: content.len() as u64,
        content,
        modified_ms: modified_epoch_ms(&sym_meta),
    })
}

/// Validates and atomically writes `content` to `scripts_dir/<name>`, returning a [`ScriptBackup`]
/// capable of restoring the prior file state if hot-reload fails.
pub(crate) fn write_script_with_backup(
    scripts_dir: &Path,
    name: &str,
    content: &str,
) -> Result<ScriptBackup, RoleplayLuaError> {
    let valid_name = validate_script_filename(name)?;
    if content.len() > MAX_CRUD_SCRIPT_BYTES {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "script '{valid_name}' exceeds maximum size ({MAX_CRUD_SCRIPT_BYTES} bytes)"
        )));
    }
    let canonical_root = canonical_scripts_root(scripts_dir)?;
    let target = canonical_root.join(valid_name);

    let previous_bytes = match fs::symlink_metadata(&target) {
        Ok(sym_meta) => {
            if sym_meta.file_type().is_symlink() {
                return Err(RoleplayLuaError::PathEscape(format!(
                    "refusing to write through symlink '{valid_name}'"
                )));
            }
            if !sym_meta.file_type().is_file() {
                return Err(RoleplayLuaError::InvalidScript(format!(
                    "target '{valid_name}' is not a regular file"
                )));
            }
            let canonical_target = fs::canonicalize(&target).map_err(|err| {
                RoleplayLuaError::Io(format!(
                    "failed to canonicalize script '{valid_name}': {err}"
                ))
            })?;
            if !canonical_target.starts_with(&canonical_root) {
                return Err(RoleplayLuaError::PathEscape(format!(
                    "script '{valid_name}' resolves outside scripts_dir"
                )));
            }
            let bytes = fs::read(&canonical_target).map_err(|err| {
                RoleplayLuaError::Io(format!("failed to back up script '{valid_name}': {err}"))
            })?;
            Some(bytes)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => {
            return Err(RoleplayLuaError::Io(format!(
                "failed to stat script '{valid_name}': {err}"
            )));
        }
    };

    write_bytes_atomically(&canonical_root, &target, valid_name, content.as_bytes())?;

    Ok(ScriptBackup {
        canonical_root,
        target,
        name: valid_name.to_owned(),
        previous_bytes,
    })
}

/// Validates and deletes `scripts_dir/<name>`, refusing to delete `director.lua`, and returning a
/// [`ScriptBackup`] capable of restoring the deleted file if hot-reload fails.
pub(crate) fn delete_script_with_backup(
    scripts_dir: &Path,
    name: &str,
) -> Result<ScriptBackup, RoleplayLuaError> {
    let valid_name = validate_script_filename(name)?;
    if valid_name.eq_ignore_ascii_case(CORE_ENTRYPOINT_FILE) {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "cannot delete core entrypoint '{CORE_ENTRYPOINT_FILE}'"
        )));
    }
    let canonical_root = canonical_scripts_root(scripts_dir)?;
    let (target, _sym_meta) = resolve_existing_script(&canonical_root, valid_name)?;
    let previous_bytes = fs::read(&target).map_err(|err| {
        RoleplayLuaError::Io(format!(
            "failed to back up script '{valid_name}' before delete: {err}"
        ))
    })?;
    fs::remove_file(&target).map_err(|err| {
        RoleplayLuaError::Io(format!("failed to delete script '{valid_name}': {err}"))
    })?;

    Ok(ScriptBackup {
        canonical_root,
        target,
        name: valid_name.to_owned(),
        previous_bytes: Some(previous_bytes),
    })
}

fn canonical_scripts_root(scripts_dir: &Path) -> Result<PathBuf, RoleplayLuaError> {
    let canonical_root = fs::canonicalize(scripts_dir).map_err(|err| {
        RoleplayLuaError::Io(format!(
            "failed to canonicalize scripts_dir '{}': {err}",
            scripts_dir.display()
        ))
    })?;
    if !canonical_root.is_dir() {
        return Err(RoleplayLuaError::Io(format!(
            "scripts_dir '{}' is not a directory",
            scripts_dir.display()
        )));
    }
    Ok(canonical_root)
}

fn resolve_existing_script(
    canonical_root: &Path,
    valid_name: &str,
) -> Result<(PathBuf, fs::Metadata), RoleplayLuaError> {
    let target = canonical_root.join(valid_name);
    let sym_meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(RoleplayLuaError::ScriptNotFound(valid_name.to_owned()));
        }
        Err(err) => {
            return Err(RoleplayLuaError::Io(format!(
                "failed to stat script '{valid_name}': {err}"
            )));
        }
    };
    if sym_meta.file_type().is_symlink() {
        return Err(RoleplayLuaError::PathEscape(format!(
            "refusing to access symlink '{valid_name}'"
        )));
    }
    if !sym_meta.file_type().is_file() {
        return Err(RoleplayLuaError::InvalidScript(format!(
            "target '{valid_name}' is not a regular file"
        )));
    }
    let canonical_target = fs::canonicalize(&target).map_err(|err| {
        RoleplayLuaError::Io(format!(
            "failed to canonicalize script '{valid_name}': {err}"
        ))
    })?;
    if !canonical_target.starts_with(canonical_root) {
        return Err(RoleplayLuaError::PathEscape(format!(
            "script '{valid_name}' resolves outside scripts_dir"
        )));
    }
    Ok((canonical_target, sym_meta))
}

fn write_bytes_atomically(
    canonical_root: &Path,
    target: &Path,
    valid_name: &str,
    bytes: &[u8],
) -> Result<(), RoleplayLuaError> {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stem = valid_name.strip_suffix(".lua").unwrap_or("script");
    let tmp_path = canonical_root.join(format!(".df_lua_tmp_{pid}_{seq}_{stem}.tmp"));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(RoleplayLuaError::Io(format!(
            "failed to stage atomic write for '{valid_name}': {err}"
        )));
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(RoleplayLuaError::Io(format!(
            "failed to commit atomic write for '{valid_name}': {err}"
        )));
    }

    Ok(())
}

fn modified_epoch_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t: SystemTime| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
