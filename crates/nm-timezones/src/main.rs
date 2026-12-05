use std::{net-> ::IpAddr, path::Path, str::FromStr, time::Duration};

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

use tzlookup::lookup as tzget;
use tzlookup::systemd as tzSystemd;

use common::connection_files::{ConnectionFileStore, ConnectionFile};
use common::timezone::{InterfaceTimezone, DhcpTimezone, TzdbTimezone};



#[derive(Debug, clap::Parser)]
pub struct Args {
    #[command(flatten)]
    pub dispatcher: DispatcherArgs,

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


async fn run(args: Args) -> anyhow::Result<()> {

    let store = ConnectionFileStore::new(
        "/var/lib/すtimezone/connections",
        "cbor",
    )?;
    store.create_dir_all()?;

    let Some(connection_uuid) = args.dispatcher.connection_uuid else {
        return Err(anyhow!("No connection UUID"));
    };
    let connection_file = store.get(connection_uuid);

    use common::DispatcherAction as da;
    match args.dispatcher.action {
        da::Up |
        da::Hostname |
        da::VpnUp |
        da::Reapply |
        da::Dhcp6Change |
        da::Dhcp4Change |
        da::ConnectivityChange |
        da::DnsChange
        => {
            match (
                args.dispatcher.dhcp6_tzdb_timezone,
                args.dispatcher.dhcp6_posix_timezone,
            ) {
                (Some(tzdb), Some(_)) |
                (Some(tzdb), None) => {
                    let tz = DhcpTimezone::TZDB(
                        TzdbTimezone::new(tzdb)
                            .inspect_err(|e| error!(
                                error = %e, "Failed to create TZDB timezone"
                            ))?
                    );

                    let interface_tz = InterfaceTimezone{
                        version: 1,
                        interface: args.dispatcher.interface,
                        dhcp_timezone: tz,
                        expires: jiff::Timestamp::now()
                            .checked_add(Duration::from_hours(24))?,
                    };

                    let mut bytes = Vec::with_capacity(256);
                    ciborium::ser::into_writer(&interface_tz, bytes);
                    connection_file.write(&bytes);
                    info!("{}", tzdb);
                    return AOk(());
                }
                (None, Some(posix)) => {
                    warn!("no tzdb but posix (not implmented): {}", posix);
                    return AOk(());
                }
                (None, None) => {}
            }
            set_tz().await
        }

        da::PreUp |
        da::Down |
        da::PreDown |

        da::VpnPreUp |
        da::VpnDown |
        da::VpnPreDown |

        da::DeviceAdd |
        da::DeviceDelete
        => {}

        da::Unknown(unk) => {
            warn!("unknown dispatcher action: {}", unk)
        }
    }


    // NetworkManager is queried independently.
    let mut active_uuids = get_active_connection_uuids().await?;
    active_uuids.insert(connection_uuid);

    let removed = store.prune(&active_uuids)?;

    for path in removed {
        println!("Removed stale connection file: {}", path.display());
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

    match run(args) {
        Err(e) => {
            error!("error: {}", e)
        }
        Ok(_) => {}
    }

}
