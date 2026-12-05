

use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use nmrs::{ActiveConnection, NetworkManager};
use tempfile::NamedTempFile;
use uuid::Uuid;


// -----------------------------------------------------------------------------
// Errors
// -----------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ConnectionFileError {
    #[error("File extension cannot be empty")]
    EmptyExtension,

    #[error("Invalid file extension: {0:?}")]
    InvalidExtension(String),

    #[error("Failed to {operation} `{path}`: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn io_error(
    operation: &'static str,
    path: impl AsRef<Path>,
    source: io::Error,
) -> ConnectionFileError {
    ConnectionFileError::Io {
        operation,
        path: path.as_ref().to_path_buf(),
        source,
    }
}


// -----------------------------------------------------------------------------
// ConnectionFileStore
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ConnectionFileStore {
    directory: PathBuf,
    extension: String,
}

impl ConnectionFileStore {
    /// Create a store for files named `<uuid>.<extension>`.
    ///
    /// Accepts both "conf" and ".conf".
    ///
    /// Does not create the directory.
    pub fn new(
        directory: impl AsRef<Path>,
        extension: impl AsRef<str>,
    ) -> Result<Self, ConnectionFileError> {
        let directory = directory.as_ref();

        let directory = if directory.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            directory.to_path_buf()
        };

        let extension = normalize_extension(extension.as_ref())?;

        Ok(Self {
            directory,
            extension,
        })
    }

    /// Return the configured directory.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Return the configured file extension.
    pub fn extension(&self) -> &str {
        &self.extension
    }

    /// Create the directory if it does not exist.
    pub fn create_dir_all(&self) -> Result<(), ConnectionFileError> {
        fs::create_dir_all(&self.directory)
            .map_err(|e| io_error("create directory", &self.directory, e))
    }

    /// Get a handle representing a particular connection's file.
    pub fn get(&self, uuid: Uuid) -> ConnectionFile {
        let filename = format!("{}.{}", uuid.hyphenated(), self.extension);

        ConnectionFile {
            uuid,
            path: self.directory.join(filename),
        }
    }

    /// List all valid connection files in the configured directory.
    ///
    /// Only considers:
    /// - Direct children of the configured directory.
    /// - Regular files (not directories or symlinks).
    /// - Files with the configured extension.
    /// - Files whose basename is a canonical hyphenated UUID.
    ///
    /// Files without valid UUID filenames are ignored.
    pub fn list(&self) -> Result<Vec<ConnectionFile>, ConnectionFileError> {
        let entries = fs::read_dir(&self.directory)
            .map_err(|e| io_error("read directory", &self.directory, e))?;

        let mut files = Vec::new();

        for entry in entries {
            let entry = entry.map_err(|e| {
                io_error("read directory entry", &self.directory, e)
            })?;

            let path = entry.path();

            let file_type = entry.file_type()
                .map_err(|e| io_error("inspect file", &path, e))?;

            // Never follow symlinks, directories, etc.
            if !file_type.is_file() {
                continue;
            }

            // Only consider the configured extension.
            if path.extension() != Some(OsStr::new(&self.extension)) {
                continue;
            }

            let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
                continue;
            };

            // Only accept canonical UUID filenames.
            let Some(uuid) = parse_canonical_uuid(stem) else {
                continue;
            };

            files.push(ConnectionFile {
                uuid,
                path,
            });
        }

        Ok(files)
    }

    /// Remove files belonging to connections that are no longer active.
    ///
    /// Only considers:
    /// - Direct children of the configured directory.
    /// - Regular files (not directories or symlinks).
    /// - Files with the configured extension.
    /// - Files whose basename is a canonical hyphenated UUID.
    ///
    /// Files without valid UUID filenames are left untouched.
    ///
    /// Returns the paths of successfully removed files.
    /// Remove files belonging to connections that are no longer active.
    ///
    /// Returns the paths of successfully removed files.
    pub fn prune(
        &self,
        active_uuids: &HashSet<Uuid>,
    ) -> Result<Vec<PathBuf>, ConnectionFileError> {
        let mut removed_files = Vec::new();

        for file in self.list()? {
            if active_uuids.contains(&file.uuid()) {
                continue;
            }

            if file.delete()? {
                removed_files.push(file.path().to_path_buf());
            }
        }

        Ok(removed_files)
    }
}


// -----------------------------------------------------------------------------
// ConnectionFile
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ConnectionFile {
    uuid: Uuid,
    path: PathBuf,
}

impl ConnectionFile {
    /// Return the connection UUID.
    pub fn uuid(&self) -> Uuid {
        self.uuid
    }

    /// Return the file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Check whether the file exists.
    pub fn exists(&self) -> Result<bool, ConnectionFileError> {
        self.path
            .try_exists()
            .map_err(|e| io_error("check file existence", &self.path, e))
    }

    /// Read the entire file.
    pub fn read(&self) -> Result<Vec<u8>, ConnectionFileError> {
        fs::read(&self.path)
            .map_err(|e| io_error("read file", &self.path, e))
    }

    /// Atomically write contents to the file.
    ///
    /// Creates a temporary file in the same directory, writes and synchronizes
    /// its contents, then atomically replaces the destination.
    ///
    /// Finally synchronizes the containing directory.
    pub fn write(
        &self,
        contents: impl AsRef<[u8]>,
    ) -> Result<(), ConnectionFileError> {
        let parent = self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        // Create the temporary file on the same filesystem as the target.
        let mut temporary = NamedTempFile::new_in(parent)
            .map_err(|e| {
                io_error("create temporary file in", parent, e)
            })?;

        // Write the new contents.
        temporary.write_all(contents.as_ref())
            .map_err(|e| {
                io_error("write temporary contents for", &self.path, e)
            })?;

        // Make sure the temporary file's contents reach the filesystem.
        temporary.as_file().sync_all()
            .map_err(|e| {
                io_error("synchronize temporary contents for", &self.path, e)
            })?;

        // Atomically replace the destination.
        let persisted = temporary.persist(&self.path)
            .map_err(|e| {
                io_error("atomically replace file", &self.path, e.error)
            })?;

        drop(persisted);

        // Synchronize the directory entry so the rename is durable.
        let directory = File::open(parent)
            .map_err(|e| {
                io_error("open containing directory for synchronization", parent, e)
            })?;

        directory.sync_all()
            .map_err(|e| {
                io_error("synchronize containing directory for", &self.path, e)
            })?;

        Ok(())
    }

    /// Delete the file.
    ///
    /// Returns true if a file was removed, false if it did not exist.
    pub fn delete(&self) -> Result<bool, ConnectionFileError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(true),

            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Ok(false)
            }

            Err(e) => {
                Err(io_error("remove file", &self.path, e))
            }
        }
    }
}


// -----------------------------------------------------------------------------
// Helpers
// -----------------------------------------------------------------------------

fn normalize_extension(
    extension: &str,
) -> Result<String, ConnectionFileError> {
    let extension = extension.strip_prefix('.').unwrap_or(extension);

    if extension.is_empty() {
        return Err(ConnectionFileError::EmptyExtension);
    }

    // An extension must be a single filename suffix, not a path.
    if extension.chars().any(|c| {
        matches!(c, '.' | '/' | '\\') || c.is_control()
    }) {
        return Err(ConnectionFileError::InvalidExtension(
            extension.to_owned(),
        ));
    }

    Ok(extension.to_owned())
}

fn parse_canonical_uuid(stem: &str) -> Option<Uuid> {
    let uuid = Uuid::parse_str(stem).ok()?;

    // Only accept the regular 8-4-4-4-12 UUID filename representation.
    // Uppercase hex digits are also accepted.
    let canonical = uuid.hyphenated().to_string();

    if canonical.eq_ignore_ascii_case(stem) {
        Some(uuid)
    } else {
        None
    }
}


// -----------------------------------------------------------------------------
// NetworkManager integration (separate from filesystem storage)
// -----------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ActiveConnectionUuidError {
    #[error(transparent)]
    NetworkManager(#[from] nmrs::ConnectionError),

    #[error("NetworkManager returned invalid connection UUID: {value}")]
    InvalidUuid {
        value: String,
        #[source]
        source: uuid::Error,
    },

    #[error("NetworkManager returned an unsupported active connection variant")]
    UnsupportedConnectionType,
}

/// Retrieve UUIDs for all connections currently listed as active by NetworkManager.
pub async fn get_active_connection_uuids(
) -> Result<HashSet<Uuid>, ActiveConnectionUuidError> {
    let nm = NetworkManager::new().await?;
    let connections = nm.list_active_connections().await?;

    let mut active_uuids = HashSet::with_capacity(connections.len());

    for connection in connections {
        let value = match connection {
            ActiveConnection::Wired(c) => c.uuid,
            ActiveConnection::Wifi(c) => c.uuid,
            ActiveConnection::Vpn(c) => c.uuid,
            ActiveConnection::Other(c) => c.uuid,

            // Fail closed if nmrs adds a new variant in the future.
            _ => {
                return Err(
                    ActiveConnectionUuidError::UnsupportedConnectionType
                );
            }
        };

        let uuid = Uuid::parse_str(&value)
            .map_err(|source| {
                ActiveConnectionUuidError::InvalidUuid {
                    value,
                    source,
                }
            })?;

        active_uuids.insert(uuid);
    }

    Ok(active_uuids)
}







#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_file_round_trip() {
        let dir = tempfile::tempdir().unwrap();

        let store = ConnectionFileStore::new(
            dir.path(),
            ".conf",
        ).unwrap();

        let uuid = Uuid::parse_str(
            "550e8400-e29b-41d4-a716-446655440000"
        ).unwrap();

        let file = store.get(uuid);

        file.write(b"hello world").unwrap();

        assert!(file.exists().unwrap());
        assert_eq!(file.read().unwrap(), b"hello world");

        assert!(file.delete().unwrap());
        assert!(!file.exists().unwrap());
        assert!(!file.delete().unwrap());
    }

    #[test]
    fn prune_only_removes_inactive_uuid_files() {
        let dir = tempfile::tempdir().unwrap();

        let store = ConnectionFileStore::new(
            dir.path(),
            "conf",
        ).unwrap();

        let active = Uuid::parse_str(
            "550e8400-e29b-41d4-a716-446655440000"
        ).unwrap();

        let stale = Uuid::parse_str(
            "6ba7b810-9dad-11d1-80b4-00c04fd430c8"
        ).unwrap();

        let active_file = store.get(active);
        let stale_file = store.get(stale);

        active_file.write(b"active").unwrap();
        stale_file.write(b"stale").unwrap();

        // Unrelated files must remain untouched.
        fs::write(
            dir.path().join("backup.conf"),
            b"backup",
        ).unwrap();

        fs::write(
            dir.path().join(format!("{stale}.txt")),
            b"other extension",
        ).unwrap();

        let active_uuids = HashSet::from([active]);

        let removed = store.prune(&active_uuids).unwrap();

        assert_eq!(
            removed,
            vec![stale_file.path().to_path_buf()]
        );

        assert!(active_file.exists().unwrap());
        assert!(!stale_file.exists().unwrap());

        assert!(dir.path().join("backup.conf").exists());
        assert!(dir.path().join(format!("{stale}.txt")).exists());
    }
}
