use std::{net::IpAddr, path::Path, str::FromStr, time::Duration};

use anyhow::Ok as AOk;
use anyhow::anyhow;
use bytesize::ByteSize;

#[allow(unused_imports)]
use tracing::{
	trace,
	debug,
	info,
	warn,
	error,
};
#[allow(unused_imports)]
use common::{
	boxed_log
};

use clap;
use clap::Parser;
use common::{
	DispatcherArgs,
	LogArgs,
	init_logging,
	set_niceness,
	log_file_to_default,
	Nice,
};
use std::fs;

use uuid::Uuid;

use tzlookup::lookup as tzget;
use tzlookup::systemd as tzSystemd;

use common::connection_files::{ConnectionFileStore, ConnectionFile};
use common::timezone::{InterfaceTimezone, DhcpTimezone, TzdbTimezone, PosixTimezone};

use consolidate_timezones::most_similar;



#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TimezonePreference {
	Tzdb,
	Posix,
}

#[derive(Debug, clap::Parser)]
#[command(version, about)]
pub struct Args {

	#[arg(
		short = 't',
		long = "timezone-preference",
		value_enum,
		default_value_t = TimezonePreference::Tzdb
	)]
	pub timezone_preference: TimezonePreference,

	#[command(flatten)]
	pub log: LogArgs,

}

async fn set_tz() {
	match tzget::get_timezone(
		tzget::TimezoneLookupStrategy::MostFrequent,
		Duration::from_secs(5),
		None,
	) {
		Ok(timezone) => {
			info!("Found timezone {}", timezone);
			match tzSystemd::set_tz(timezone.identifier()).await {
				Err(e) => {
					error!("Error setting timezone: {}", e)
				}
				Ok(()) => {
					info!("=== Set timezone to {} ===", timezone)
				}

			}
		},
		Err(e) => error!("Failed to determine timezone: {}", e),
	}
}




#[derive(Debug, thiserror::Error)]
pub enum ConnectionTimezoneError {
	#[error(transparent)]
	ConnectionFile(#[from] common::connection_files::ConnectionFileError),

	#[error("Failed to deserialize timezone data from connection {uuid}")]
	Cbor {
		uuid: Uuid,
		#[source]
		source: ciborium::de::Error<std::io::Error>,
	},
}

pub fn collect_unexpired_timezones(
	connection_files: &[ConnectionFile],
) -> Result<
	(Vec<TzdbTimezone>, Vec<PosixTimezone>),
	ConnectionTimezoneError,
> {
	let now = jiff::Timestamp::now();

	let mut tzdb_timezones = Vec::new();
	let mut posix_timezones = Vec::new();

	for file in connection_files {
		let contents = file.read()?;

		let timezone: InterfaceTimezone =
			ciborium::from_reader(contents.as_slice()).map_err(|source| {
				ConnectionTimezoneError::Cbor {
					uuid: file.uuid(),
					source,
				}
			})?;

		// Ignore expired entries.
		if timezone.expires <= now {
			continue;
		}

		if let Some(tzdb) = timezone.dhcp_tzdb_timezone {
			tzdb_timezones.push(tzdb);
		}

		if let Some(posix) = timezone.dhcp_posix_timezone {
			posix_timezones.push(posix);
		}
	}

	Ok((tzdb_timezones, posix_timezones))
}


pub fn install_timezone(
    timezone: &PosixTimezone,
) -> anyhow::Result<()> {

    let bytes = common::timezone::posix_rule_to_tzif(timezone)?;

    let path = Path::new(
        "/usr/share/zoneinfo/Custom/PosixDetected"
    );

    fs::create_dir_all(path.parent().ok_or(anyhow!("can't make parent"))?)?;
    fs::write(path, bytes)?;

    AOk(())
}

enum Timezones {
	Tzdb(Vec<TzdbTimezone>),
	Posix(Vec<PosixTimezone>),
}

async fn run(args: Args) -> anyhow::Result<()> {
	info!("");
	info!("starting timezone consolidation");

	let store = ConnectionFileStore::new(
		"/var/lib/すtimezone/connections",
		"cbor",
	)?;
	let connection_files = store.list()?;
	let (tzdbs, posixes) = collect_unexpired_timezones(&connection_files)?;


	let mut timezones: Vec<Timezones> = vec![];
	match args.timezone_preference {
		TimezonePreference::Tzdb => {
			timezones.push(
				Timezones::Tzdb(tzdbs)
			);
			timezones.push(
				Timezones::Posix(posixes)
			);
		}
		TimezonePreference::Posix => {
			timezones.push(
				Timezones::Posix(posixes)
			);
			timezones.push(
				Timezones::Tzdb(tzdbs)
			);
		}
	};

	let mut timezone: Option<String> = None;

	for timezone_type in timezones {

		match timezone_type {
			Timezones::Tzdb(tzs) => {
				if tzs.len() <= 0 {
					continue;
				}

				let current_tz = jiff::tz::TimeZone::system();

				let strs = tzs
					.iter()
					.map(|t| t.as_str())
					.collect::<Vec<_>>();

				let sim = most_similar(
					&strs,
					current_tz.iana_name(),
					50,
				);
				match sim {
					None => {}
					Some(sim) => {
						timezone = Some(sim.to_owned());
						break;
					}
				}
			}

			Timezones::Posix(tzs) => {
				if tzs.len() <= 0 {
					continue;
				}


				let strs = tzs
					.iter()
					.map(|t| t.as_str())
					.collect::<Vec<_>>();

				match most_similar(
					&strs,
					None,
					50,
				) {
					None => {}
					Some(sim) => {
						let Ok(posix) = PosixTimezone::new(sim.to_owned()) else {
							continue;
						};

						if install_timezone(&posix).is_ok() {
							timezone = Some("Custom/PosixDetected".into());
							break;
						}
					}
				}
			}

		}
	}

	if timezone.is_none() {
		info!("No DHCP timezone, using internet estimate");
		timezone = Some(tzget::get_timezone(
			tzget::TimezoneLookupStrategy::MostFrequent,
			Duration::from_secs(5),
			None,
		)?
			.identifier()
			.to_owned());
	}

	if let Some(timezone) = timezone {
		info!("Found timezone {}", timezone);
		match tzSystemd::set_tz(&timezone).await {
			Err(e) => {
				boxed_log!(error, "Error setting timezone: {}", e)
			}
			Ok(()) => {
				boxed_log!(info, "Set timezone to {}", timezone);
			}

		}
	}

	return AOk(());
}

#[tokio::main]
async fn main() {
	let args = Args::parse();

	match set_niceness(Nice::try_from(19).unwrap()) {
		Ok(_) => {}
		Err(e) => {
			eprintln!("{}", e)
		}
	}

	let _guard = init_logging(
		log_file_to_default(
			args.log.file.as_deref(),
			"/var/log/すservices/consolidate-timezones/log.txt",
		),
		args.log.level,
		args.log.stdout_timestamps,
		ByteSize::mb(5),
		3,
	).unwrap();

	match run(args).await {
		Err(e) => {
			error!("error: {}", e)
		}
		Ok(_) => {}
	}

}






