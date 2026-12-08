//! Where `require` finds a module: the templates of `package.path`, relative to the battle assets
//! root, tried in order. `require("rules")` is `rules/init.lua`, `require("rules.attack")` is
//! `rules/attack.lua`, and a bare name is also looked up in `rules/`, `data/` and `scripts/`.
use std::path::Path;

/// `package.path`, relative to the assets root.
pub(crate) const MODULE_PATHS: [&str; 5] = [
    "?.lua",
    "?/init.lua",
    "rules/?.lua",
    "data/?.lua",
    "scripts/?.lua",
];

/// The folders whose saved files are reloaded.
pub(crate) const WATCHED_FOLDERS: [&str; 4] = ["rules", "scripts", "data", "scenes"];

/// A module's file, relative to the root with `/` separators, and its source.
pub(crate) struct ModuleSource {
    pub(crate) file: String,
    pub(crate) source: String,
}

/// Finds and reads a module, or says which files were tried.
pub(crate) fn find_module(root: &Path, name: &str) -> Result<ModuleSource, String> {
    if !is_module_name(name) {
        return Err(format!("invalid module name '{name}'"));
    }
    let relative_name = name.replace('.', "/");
    let candidates: Vec<String> = MODULE_PATHS
        .iter()
        .map(|template| template.replace('?', &relative_name))
        .collect();
    for file in &candidates {
        let path = root.join(file);
        if !path.is_file() {
            continue;
        }
        return match std::fs::read_to_string(&path) {
            Ok(source) => Ok(ModuleSource {
                file: file.clone(),
                source,
            }),
            Err(error) => Err(format!(
                "module '{name}' could not be read from {file}: {error}"
            )),
        };
    }
    Err(format!(
        "module '{name}' not found; tried {}",
        candidates.join(", ")
    ))
}

fn is_module_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|letter| letter.is_ascii_alphanumeric() || "_-".contains(letter))
        })
}

#[cfg(test)]
mod tests {
    use super::is_module_name;

    #[test]
    fn module_names_are_dotted_words_and_never_reach_outside_the_root() {
        assert!(is_module_name("rules.attack"));
        assert!(is_module_name("data.monsters"));
        assert!(!is_module_name("../secret"));
        assert!(!is_module_name("rules..attack"));
        assert!(!is_module_name("rules/attack"));
        assert!(!is_module_name(""));
    }
}
