use std::{net::IpAddr, path::Path, str::FromStr, time::Duration};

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
                    info!("{}", tzdb);
                    return
                }
                (None, Some(posix)) => {
                    warn!("no tzdb but posix (not implmented): {}", posix);
                    return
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
}
