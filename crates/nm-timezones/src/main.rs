//TODO: add correct expiry time
//TODO: wifi posix timezone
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
use zbus_systemd::systemd1::ManagerProxy;
use zbus_systemd::{zbus};


use std::{
    collections::HashSet,
};

use uuid::Uuid;

use tzlookup::lookup as tzget;
use tzlookup::systemd as tzSystemd;

use common::connection_files::{
	ConnectionFileStore,
	ConnectionFile,
	get_active_connection_uuids,
};
use common::timezone::{
	InterfaceTimezone,
	DhcpTimezone,
	TzdbTimezone,
	PosixTimezone,
};



#[derive(Debug, clap::Parser)]
#[command(version, about)]
pub struct Args {
	#[command(flatten)]
	pub dispatcher: DispatcherArgs,

	#[command(flatten)]
	pub log: LogArgs,

}

async fn update_tz() -> anyhow::Result<()> {
    let connection = zbus::Connection::system().await?;

    let manager = ManagerProxy::new(&connection).await?;

    manager
        .start_unit(
			"consolidate-timezones.service".into(),
			"replace".into(),
		)
        .await?;

    AOk(())
}

async fn run(args: Args) -> anyhow::Result<()> {
	let mut timezone_changed = false;
	let mut active_uuids: HashSet<Uuid> = Default::default();

	let store = ConnectionFileStore::new(
		"/var/lib/すtimezone/connections",
		"cbor",
	)?;
	store.create_dir_all()?;



	use common::DispatcherAction as da;
	match (args.dispatcher.action, args.dispatcher.connection_uuid) {
		(
			da::Up |
			da::Hostname |
			da::VpnUp |
			da::Reapply |
			da::Dhcp6Change |
			da::Dhcp4Change |
			da::ConnectivityChange |
			da::DnsChange,

			Some(connection_uuid)
		)
		=> {
			active_uuids.insert(connection_uuid);

			let connection_file = store.get(connection_uuid);
			let mut tzdb_timezone: Option<TzdbTimezone> = None;
			let mut posix_timezone: Option<PosixTimezone> = None;

			match args.dispatcher.dhcp6_tzdb_timezone {
				Some(tzdb_str) => {
					tzdb_timezone = Some(TzdbTimezone::new(tzdb_str)
						.inspect_err(|e| error!(
							error = %e, "Failed to create TZDB timezone"
						))?)
				}
				None => {}
			}

			match args.dispatcher.dhcp6_posix_timezone {
				Some(posix_str) => {
					posix_timezone = Some(PosixTimezone::new(posix_str)
						.inspect_err(|e| error!(
							error = %e, "Failed to create Posix timezone"
						))?)
				}
				None => {}
			}

			match (
				&tzdb_timezone,
				&posix_timezone,
			) {
				(Some(_), Some(_)) |
				(Some(_), None) |
				(None, Some(_)) => {

					let interface_tz = InterfaceTimezone{
						version: 2,
						interface: args.dispatcher.interface,
						dhcp_tzdb_timezone: tzdb_timezone,
						dhcp_posix_timezone: posix_timezone,
						wifi_posix_timezone: None,
						expires: jiff::Timestamp::now()
							.checked_add(Duration::from_hours(24))?,
					};

					let mut bytes = Vec::with_capacity(256);

					ciborium::ser::into_writer(&interface_tz, &mut bytes)?;

					let existing = connection_file.read();
					let changed = match existing {
						Ok(existing) => {
							let existing_tz: Result<
								InterfaceTimezone,
								ciborium::de::Error<std::io::Error>,
							> = ciborium::from_reader(existing.as_slice());


							match existing_tz {
								Ok(existing_tz) => {
									existing_tz.dhcp_tzdb_timezone != interface_tz.dhcp_tzdb_timezone ||
									existing_tz.dhcp_posix_timezone != interface_tz.dhcp_posix_timezone

								}
								Err(_) => {
									true
								}
							}
						}
						Err(_) => {
							true
						}
					};

					connection_file.write(&bytes)?;
					if changed {
						timezone_changed = true;
					}
				}
				(None, None) => {
					if connection_file.exists()? {
						connection_file.delete()?;
						timezone_changed = true;
					}
				}
			}
		}

		(
			da::PreUp |
			da::Down |
			da::PreDown |

			da::VpnPreUp |
			da::VpnDown |
			da::VpnPreDown |

			da::DeviceAdd |
			da::DeviceDelete,

			_
		)
		=> {}

		(da::Unknown(unk), _) => {
			warn!("Unknown dispatcher action: {}", unk)
		}

		(action, None) => {
			error!("No connection UUID, action: {}", action)
		}
	}


	active_uuids.extend(get_active_connection_uuids().await?);

	let pruned = store.prune(&active_uuids)?;

	if pruned.len() > 0 {
		info!(
			"pruned: {}",
			pruned.iter()
				.map(|path| path.display().to_string())
				.collect::<Vec<_>>()
				.join(", "),
		);

		timezone_changed = true;
	}


	if timezone_changed {
		match update_tz().await {
			Ok(_) => {}
			Err(e) => {
				error!("Error starting TZ update service: {}", e)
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
			"/var/log/NetworkManager_dispatchers/nm-timezones/log.txt",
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
