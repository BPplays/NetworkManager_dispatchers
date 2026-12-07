pub mod connection_files;
pub mod timezone;

#[allow(unused_imports)]
use tracing::{
    trace,
    debug,
    info,
    warn,
    error,
};


use bytesize::ByteSize;

use ltrace::{RollingWriter, Rotation};
use tracing_appender::non_blocking;
use tracing_appender::non_blocking::{WorkerGuard};
use tracing_subscriber::{
	layer::SubscriberExt,
	util::SubscriberInitExt,
	EnvFilter,
};
use tracing_subscriber::fmt::{
	format::Writer,
	time::{FormatTime, SystemTime},
};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::util::TryInitError;

use std::io::IsTerminal;
use std::{
	collections::HashSet,
	error::Error,
	ffi::OsStr,
	fs,
	io,
	path::{Path, PathBuf},
};

use nmrs::{ActiveConnection, NetworkManager};

use strum::{Display, EnumString};
use std::str::FromStr;
use uuid::Uuid;


#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum StdoutTimestamps {
	/// Automatically detect based on whether stdout is a terminal
	Auto,

	Always,
	Never,
}


struct ConditionalTimer {
	enabled: bool,
}

impl FormatTime for ConditionalTimer {
	fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
		if self.enabled {
			SystemTime.format_time(w)
		} else {
			Ok(())
		}
	}
}



#[derive(Debug, thiserror::Error)]
pub enum InitLoggingError {
    #[error("failed to create log directory {path}")]
    CreateLogDirectory {
        path: String,
        #[source]
        source: std::io::Error,
    },

	#[error("failed to build rolling log writer for {path}")]
	RollingWriter {
		path: String,
		#[source]
		source: std::io::Error,
	},

	#[error(
		"failed to initialize tracing subscriber\npath: {}\nfilter: {filter}",
		path.as_deref().unwrap_or("<stdout only>")
	)]
	SubscriberInit {
		path: Option<String>,
		filter: String,
		#[source]
		source: TryInitError,
	},
}

pub fn init_logging(
	path: Option<impl AsRef<Path>>,
	level: LevelFilter,
	stdout_timestamps: StdoutTimestamps,
	max_file_size: ByteSize,
	max_files: usize,
) -> Result<Option<WorkerGuard>, InitLoggingError> {
	let path = path.as_ref().map(AsRef::as_ref);

	let filter = EnvFilter::try_from_default_env()
		.unwrap_or_else(|_| EnvFilter::new(level.to_string()));

	let enable_stdout_timestamps = match stdout_timestamps {
		StdoutTimestamps::Auto => std::io::stdout().is_terminal(),
		StdoutTimestamps::Always => true,
		StdoutTimestamps::Never => false,
	};

	let stdout_layer = tracing_subscriber::fmt::layer()
		.with_writer(std::io::stdout)
		.with_timer(ConditionalTimer {
			enabled: enable_stdout_timestamps,
		});

	if let Some(path) = path {
		if let Some(parent) = path.parent().filter(
			|p| !p.as_os_str().is_empty()
		) {
			std::fs::create_dir_all(parent).map_err(|source| {
				InitLoggingError::CreateLogDirectory {
					path: parent.display().to_string(),
					source,
				}
			})?;
		}

		let writer = RollingWriter::builder(&path)
			.rotation(Rotation::Never)
			.max_file_size(max_file_size.as_u64())
			.max_files(max_files)
			.build()
			.map_err(|source| InitLoggingError::RollingWriter {
				path: path.to_string_lossy().to_string(),
				source,
			})?;

		let (file_writer, guard) = non_blocking(writer);

		tracing_subscriber::registry()
			.with(filter.clone())
			.with(stdout_layer)
			.with(
				tracing_subscriber::fmt::layer()
					.with_writer(file_writer)
					.with_ansi(false),
			)
			.try_init()
			.map_err(|source| InitLoggingError::SubscriberInit {
				path: Some(path.to_string_lossy().to_string()),
				filter: filter.to_string(),
				source,
			})?;

		Ok(Some(guard))
	} else {
		tracing_subscriber::registry()
			.with(filter.clone())
			.with(stdout_layer)
			.try_init()
			.map_err(|source| InitLoggingError::SubscriberInit {
				path: None,
				filter: filter.to_string(),
				source,
			})?;

		Ok(None)
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nice(i8);

impl std::fmt::Display for Nice {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		self.0.fmt(f)
	}
}

#[derive(Debug, thiserror::Error)]
pub enum SetNiceError {
	#[error("failed to set niceness: {0}")]
	Set(#[source] io::Error),

	#[error("failed to retrieve niceness: {0}")]
	Get(#[source] io::Error),

	#[error("niceness mismatch: requested {requested}, got {actual}")]
	Mismatch {
		requested: Nice,
		actual: Nice,
	},
}

macro_rules! impl_try_from_int_nice {
	($($ty:ty),*) => {
		$(
			impl TryFrom<$ty> for Nice {
				type Error = std::io::Error;

				fn try_from(value: $ty) -> Result<Self, Self::Error> {

					if (-20..=19).contains(&value) {
						let value = i8::try_from(value).map_err(|_| {
							std::io::Error::from(
								std::io::ErrorKind::InvalidInput
							)
						})?;

						Ok(Self(value))
					} else {
						Err(std::io::Error::from(
							std::io::ErrorKind::InvalidInput
						))
					}
				}
			}
		)*
	};
}

impl_try_from_int_nice!(
	i8, i16, i32, i64, i128, isize
);

macro_rules! impl_from_nice_int {
	($($ty:ty),*) => {
		$(
			impl From<Nice> for $ty {
				fn from(nice: Nice) -> Self {
					nice.0 as $ty
				}
			}
		)*
	};
}

impl_from_nice_int!(
	i8, i16, i32, i64, i128, isize
);

/// Retrieves the calling thread's niceness.
pub fn get_current_niceness() -> io::Result<Nice> {
	let priority: i32;
	let errno: i32;

	unsafe {
		// getpriority() can legitimately return -1.
		*libc::__errno_location() = 0;

		priority = libc::getpriority(libc::PRIO_PROCESS, 0);
		errno = *libc::__errno_location();
	}

	if priority == -1 && errno != 0 {
		return Err(io::Error::from_raw_os_error(errno));
	}

	Nice::try_from(priority)
}

/// Sets and verifies the calling thread's niceness.
pub fn set_niceness(nice: Nice) -> Result<(), SetNiceError> {
	let result = unsafe {
		libc::setpriority(
			libc::PRIO_PROCESS,
			0,
			nice.into(),
		)
	};

	if result == -1 {
		return Err(SetNiceError::Set(
			io::Error::last_os_error(),
		));
	}

	let actual = get_current_niceness()
		.map_err(SetNiceError::Get)?;

	if actual != nice {
		return Err(SetNiceError::Mismatch {
			requested: nice,
			actual,
		});
	}

	Ok(())
}


#[derive(Debug, thiserror::Error)]
pub enum CleanupConnectionFilesError {
	#[error(transparent)]
	NetworkManager(#[from] nmrs::ConnectionError),

	#[error(transparent)]
	Io(#[from] io::Error),

	#[error("File extension cannot be empty")]
	EmptyExtension,

	#[error("Unknown NetworkManager connection type; refusing to clean up")]
	UnknownConnectionType,
}

pub async fn cleanup_connection_files(
	dir: impl AsRef<Path>,
	extension: &str,
) -> Result<Vec<PathBuf>, CleanupConnectionFilesError> {
	let extension = extension.strip_prefix('.').unwrap_or(extension);

	if extension.is_empty() {
		return Err(CleanupConnectionFilesError::EmptyExtension);
	}

	let nm = NetworkManager::new().await?;
	let connections = nm.list_active_connections().await?;

	let mut active_uuids: HashSet<String> = HashSet::with_capacity(connections.len());

	for connection in connections {
		let uuid = match connection {
			ActiveConnection::Wired(c) => c.uuid,
			ActiveConnection::Wifi(c) => c.uuid,
			ActiveConnection::Vpn(c) => c.uuid,
			ActiveConnection::Other(c) => c.uuid,
			_ => return Err(CleanupConnectionFilesError::UnknownConnectionType),
		};

		active_uuids.insert(uuid);
	}

	let mut removed_files = Vec::new();

	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let file_type = entry.file_type()?;

		if !file_type.is_file() {
			continue;
		}

		let path = entry.path();

		if path.extension() != Some(OsStr::new(extension)) {
			continue;
		}

		let is_active = path
			.file_stem()
			.and_then(OsStr::to_str)
			.is_some_and(|uuid| active_uuids.contains(uuid));

		if !is_active {
			fs::remove_file(&path)?;
			removed_files.push(path);
		}
	}

	Ok(removed_files)
}



#[derive(Debug, Clone, PartialEq, Eq, EnumString, Display)]
#[strum(serialize_all = "kebab-case")]
pub enum DispatcherAction {
	Hostname,
	PreUp,
	Up,
	PreDown,
	Down,
	VpnPreUp,
	VpnUp,
	VpnPreDown,
	VpnDown,
	Dhcp6Change,
	Dhcp4Change,
	ConnectivityChange,
	Reapply,
	DnsChange,
	DeviceAdd,
	DeviceDelete,

	#[strum(default)]
	Unknown(String),
}

#[derive(Debug, clap::Args)]
pub struct DispatcherArgs {
	pub interface: String,

	#[arg(value_enum, ignore_case(true))]
	pub action: DispatcherAction,

	#[arg(env = "DHCP6_DHCP6_NAME_SERVERS")]
	pub dhcp6_dns_servers: Option<String>,

	#[arg(env = "DHCP6_DHCP6_NTP_SERVERS")]
	pub dhcp6_ntp_servers: Option<String>,

	#[arg(env = "DHCP6_POSIX_TIMEZONE")]
	pub dhcp6_posix_timezone: Option<String>,

	#[arg(env = "DHCP6_TZDB_TIMEZONE")]
	pub dhcp6_tzdb_timezone: Option<String>,

	#[arg(env = "DHCP6_FQDN_FQDN")]
	pub dhcp6_fqdn: Option<String>,

	#[arg(env = "DHCP6_DHCP6_CLIENT_ID")]
	pub dhcp6_client_id: Option<String>,

	// TODO: make this parse stuff
	#[arg(env = "DHCP6_IP6_ADDRESS")]
	pub dhcp6_address_string: Option<String>,


	#[arg(env = "CONNECTION_UUID")]
	pub connection_uuid: Option<Uuid>,
}


#[derive(Debug, clap::Args)]
pub struct LogArgs {
	#[arg(short = 'l', long = "log-file")]
	pub file: Option<PathBuf>,

	#[arg(
		long = "log-level",
		// default_value = "info",
		// default_value = "debug",
		default_value = "info",
		value_parser = clap::value_parser!(LevelFilter)
	)]
	pub level: LevelFilter,

	/// Control timestamps in stdout logs
	#[arg(
		long = "stdout-timestamps",
		value_enum,
		default_value_t = StdoutTimestamps::Auto
	)]
	pub stdout_timestamps: StdoutTimestamps,
}

pub fn log_file_to_default(
	input: Option<impl AsRef<Path>>,
	default: impl AsRef<Path>,
) -> Option<PathBuf> {
	let input = input.as_ref().map(AsRef::as_ref);
	let default = default.as_ref();

    let log_file: Option<PathBuf> = match input {
        None => Some(default.to_owned()),
        Some(path) if path == "-" => None,
        Some(path) => Some(path.to_owned()),
    };
	return log_file
}

#[macro_export]
macro_rules! boxed_log {
    ($logger:path, $($arg:tt)*) => {{
        let message = ::std::format!($($arg)*);
        let width = message.len() + 8;

        let border = "=".repeat(width);
        let empty = ::std::format!("=== {}===", " ".repeat(message.len() + 2));
        let content = ::std::format!("=== {} ===", message);

        $logger!("{border}");
        $logger!("{empty}");
        $logger!("{content}");
        $logger!("{empty}");
        $logger!("{border}");
    }};
}


#[cfg(test)]
mod tests {
	use super::*;

	fn test_set_niceness(n: i32) {
		let nice = Nice::try_from(n).unwrap();
		set_niceness(nice).unwrap();
		println!("{:#?}", get_current_niceness());
	}

	#[test]
	fn test_many_set_nicenesses() {
		// WARN: needs perms to raise niceness
		test_set_niceness(-1);
		test_set_niceness(5);
		test_set_niceness(15);
		test_set_niceness(19);
	}

	#[test]
	fn test_nice_type() {
		assert!(Nice::try_from(-21).is_err());
		assert!(Nice::try_from(20).is_err());

		assert!(Nice::try_from(-20).is_ok());
		assert!(Nice::try_from(19).is_ok());
	}


	#[test]
	fn test_dispatcher() {
		assert_eq!(
			DispatcherAction::from_str("pre-up").unwrap(),
			DispatcherAction::PreUp,
		);


		assert_eq!(
			DispatcherAction::from_str("dns-change").unwrap(),
			DispatcherAction::DnsChange,
		);

		assert_eq!(
			DispatcherAction::from_str("connectivity-change").unwrap(),
			DispatcherAction::ConnectivityChange,
		);

		assert_eq!(
			DispatcherAction::from_str("dhcp6-change").unwrap(),
			DispatcherAction::Dhcp6Change,
		);

		assert_eq!(
			DispatcherAction::from_str("reapply").unwrap(),
			DispatcherAction::Reapply,
		);


		assert_eq!(
			DispatcherAction::from_str("rehajkfdhjaskl").unwrap(),
			DispatcherAction::Unknown("rehajkfdhjaskl".to_owned()),
		);
		assert_ne!(
			DispatcherAction::from_str("rehajkfdhjaskl").unwrap(),
			DispatcherAction::Unknown("not-eq".to_owned()),
		);

		assert_eq!(
			format!("{}", DispatcherAction::Dhcp6Change),
			"dhcp6-change"
		);
		assert_ne!(
			format!("{}", DispatcherAction::Dhcp6Change),
			"Dhcp6Change"
		);

	}
}
