use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cockpit_app::service::CockpitService;
use cockpit_collector::SpecLoader;

pub(crate) fn find_dev_root(configured: Option<PathBuf>, cwd: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    find_dev_root_from(configured, cwd, exe_dir.as_deref())
}

pub(crate) fn find_dev_root_from(
    configured: Option<PathBuf>,
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
) -> Option<PathBuf> {
    configured
        .into_iter()
        .chain(
            cwd.into_iter()
                .flat_map(Path::ancestors)
                .map(Path::to_path_buf),
        )
        .chain(
            exe_dir
                .into_iter()
                .flat_map(Path::ancestors)
                .map(Path::to_path_buf),
        )
        .find(|root| {
            root.join("config/cell_catalog.json").is_file() && root.join("connectors").is_dir()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_ancestors_resolve_dev_root_when_cwd_is_outside_the_tree() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::write(root.path().join("config/cell_catalog.json"), "{}").unwrap();
        std::fs::create_dir_all(root.path().join("connectors")).unwrap();
        let exe_dir = root.path().join("target").join("release");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let cwd = tempfile::tempdir().unwrap();
        assert_eq!(
            find_dev_root_from(None, Some(cwd.path()), Some(&exe_dir)).as_deref(),
            Some(root.path())
        );

        let partial = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(partial.path().join("config")).unwrap();
        std::fs::write(partial.path().join("config/cell_catalog.json"), "{}").unwrap();
        assert_eq!(
            find_dev_root_from(None, Some(cwd.path()), Some(partial.path())),
            None
        );
        assert_eq!(
            find_dev_root_from(
                Some(root.path().to_path_buf()),
                Some(cwd.path()),
                Some(partial.path())
            )
            .as_deref(),
            Some(root.path())
        );
        assert_eq!(
            find_dev_root_from(Some(cwd.path().to_path_buf()), Some(cwd.path()), None),
            None
        );
    }
}

pub(crate) fn prepare_data_root(root: &Path) -> io::Result<()> {
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir)?;
    tempfile::tempfile_in(data_dir)?;
    Ok(())
}

// A ticker outside the catalog has no risk-cell projection to restore.
const UNMAPPED_FOCUS: &str = "data/unmapped_focus.json";

pub(crate) fn read_unmapped_focus(root: &Path) -> io::Result<Option<String>> {
    match fs::read(root.join(UNMAPPED_FOCUS)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub(crate) fn save_unmapped_focus(root: &Path, ticker: Option<&str>) -> io::Result<()> {
    let path = root.join(UNMAPPED_FOCUS);
    if let Some(ticker) = ticker {
        let mut pending = tempfile::NamedTempFile::new_in(root.join("data"))?;
        serde_json::to_writer(&mut pending, ticker)?;
        pending.persist(path)?;
        return Ok(());
    }
    match fs::remove_file(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Boots a persistent desktop runtime. Standalone roots receive connector
/// specs from the installed bundle, with the compiled specs as a fallback.
pub fn boot_service(
    dev_root: Option<PathBuf>,
    data_root: PathBuf,
    bundled_connectors: Option<&Path>,
) -> Result<Arc<CockpitService>, io::Error> {
    let standalone = dev_root.is_none();
    let root = dev_root.unwrap_or(data_root);
    let boot = || -> Result<_, Box<dyn std::error::Error>> {
        fs::create_dir_all(root.join("data"))?;
        if standalone {
            provision_specs(&root.join("connectors"), bundled_connectors)?;
        }
        Ok(CockpitService::boot_with_file_db(root.clone())?)
    };
    boot().map_err(|err| {
        io::Error::other(format!("cockpit boot failed at {}: {err}", root.display()))
    })
}

fn provision_specs(
    destination: &Path,
    bundled_connectors: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(destination)?;
    let loader = SpecLoader::new(destination);
    let files = loader.spec_files()?;
    let embedded = SpecLoader::load_embedded()?;
    let present = if files.is_empty() {
        Vec::new()
    } else {
        loader.load_all()?
    };
    let missing = embedded
        .iter()
        .filter(|entry| !present.iter().any(|spec| spec.site_id == entry.site_id))
        .collect::<Vec<_>>();
    for entry in missing {
        let filename = format!("{}.spec.json", entry.site_id);
        let mut pending = tempfile::NamedTempFile::new_in(destination)?;
        match bundled_connectors
            .map(|dir| dir.join(&filename))
            .filter(|path| path.is_file())
        {
            Some(path) => {
                // Keep auxiliary metadata from the installed spec along with its validated fields.
                let contents = fs::read_to_string(&path)?;
                let spec = SpecLoader::parse_spec_text(&path, &contents)?;
                if spec.site_id != entry.site_id {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected site_id in {}", path.display()),
                    )
                    .into());
                }
                pending.write_all(contents.as_bytes())?;
            }
            None => {
                serde_json::to_writer_pretty(&mut pending, entry)?;
                pending.write_all(b"\n")?;
            }
        }
        pending.persist(destination.join(filename))?;
    }
    Ok(())
}
