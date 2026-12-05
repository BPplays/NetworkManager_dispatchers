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
use std::fs;

use uuid::Uuid;

use tzlookup::lookup as tzget;
use tzlookup::systemd as tzSystemd;

use common::connection_files::{ConnectionFileStore, ConnectionFile};
use common::timezone::{InterfaceTimezone, DhcpTimezone, TzdbTimezone, PosixTimezone};

use strsim::jaro_winkler;



#[derive(Debug, Clone, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
enum TimezonePreference {
	Tzdb,
	Posix,
}

#[derive(Debug, clap::Parser)]
pub struct Args {

	#[arg(default_value_t = TimezonePreference::Tzdb)]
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


// pub fn most_similar<'a, S>(
//     strings: &'a [S],
//     tie_breaker: Option<&str>,
// ) -> Option<&'a str>
// where
//     S: AsRef<str>,
// {
//     if strings.is_empty() {
//         return None;
//     }
//
//     const TIE_EPSILON: f64 = 1e-12;
//
//     // Calculate the average similarity of each string
//     // against every string in the collection.
//     let similarities: Vec<f64> = strings.iter()
//         .map(|candidate| {
//             strings.iter()
//                 .map(|other| {
//                     jaro_winkler(
//                         candidate.as_ref(),
//                         other.as_ref(),
//                     )
//                 })
//                 .sum::<f64>() / strings.len() as f64
//         })
//         .collect();
//
//     // Find the highest average similarity.
//     let best_similarity = similarities.iter()
//         .copied()
//         .fold(f64::NEG_INFINITY, f64::max);
//
//     // Collect all candidates tied for the highest similarity.
//     let tied: Vec<usize> = similarities.iter()
//         .enumerate()
//         .filter_map(|(index, &similarity)| {
//             ((best_similarity - similarity).abs() <= TIE_EPSILON)
//                 .then_some(index)
//         })
//         .collect();
//
//     // Resolve ties using the optional tie breaker.
//     let best_index = match tie_breaker {
//         Some(tie_breaker) if tied.len() > 1 => {
//             tied.into_iter()
//                 .reduce(|best, candidate| {
//                     if jaro_winkler(
//                         tie_breaker,
//                         strings[candidate].as_ref(),
//                     ) > jaro_winkler(
//                         tie_breaker,
//                         strings[best].as_ref(),
//                     ) {
//                         candidate
//                     } else {
//                         best
//                     }
//                 })?
//         }
//
//         _ => tied[0],
//     };
//
//     Some(strings[best_index].as_ref())
// }

pub fn most_similar<'a, S>(
	strings: &'a [S],
	tie_breaker: Option<&str>,
	sample_size: usize,
) -> Option<&'a str>
where
	S: AsRef<str>,
{
	if strings.is_empty() {
		return None;
	}

	if strings.len() == 1 {
		return Some(strings[0].as_ref());
	}

	const TIE_EPSILON: f64 = 1e-12;

	let sample_size = sample_size.max(1).min(strings.len());

	// Select evenly distributed sample indices.
	let sample_indices: Vec<usize> = (0..sample_size)
		.map(|i| {
			i * strings.len() / sample_size
		})
		.collect();

	let mut best_index = 0;
	let mut best_similarity = f64::NEG_INFINITY;

	let mut tied = Vec::new();

	// Calculate the average similarity of each candidate
	// against the sampled strings.
	for (index, candidate) in strings.iter().enumerate() {
		let similarity = sample_indices.iter()
			.map(|&sample_index| {
				jaro_winkler(
					candidate.as_ref(),
					strings[sample_index].as_ref(),
				)
			})
			.sum::<f64>() / sample_size as f64;

		if similarity > best_similarity + TIE_EPSILON {
			best_similarity = similarity;
			best_index = index;

			tied.clear();
			tied.push(index);
		} else if (similarity - best_similarity).abs() <= TIE_EPSILON {
			tied.push(index);
		}
	}

	// Resolve ties using the optional tie breaker.
	if tied.len() > 1 {
		if let Some(tie_breaker) = tie_breaker {
			best_index = tied.into_iter()
				.max_by(|&a, &b| {
					jaro_winkler(
						tie_breaker,
						strings[a].as_ref(),
					).total_cmp(
						&jaro_winkler(
							tie_breaker,
							strings[b].as_ref(),
						)
					)
				})?;
		}
	}

	Some(strings[best_index].as_ref())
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

		tzdb_timezones.push(timezone.tzdb_timezone);
		posix_timezones.push(timezone.posix_timezone);
	}

	Ok((tzdb_timezones, posix_timezones))
}


pub fn install_timezone(
    timezone: &PosixTimezone,
) -> anyhow::Result<()> {

    let bytes = common::timezone::posix_to_tzif(timezone)?;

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
						}
					}
				}
			}

		}
	}

	if timezone.is_none() {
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
				error!("Error setting timezone: {}", e)
			}
			Ok(()) => {
				info!("=== Set timezone to {} ===", timezone)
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






#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn empty_strings_returns_none() {
		let strings: Vec<&str> = vec![];

		assert_eq!(
			most_similar(&strings, None, 10),
			None,
		);
	}

	#[test]
	fn single_string_returns_itself() {
		let strings = vec!["America/Los_Angeles"];

		assert_eq!(
			most_similar(&strings, None, 10),
			Some("America/Los_Angeles"),
		);
	}

	#[test]
	fn sample_size_larger_than_collection() {
		let strings = vec![
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angeles",
		];

		assert_eq!(
			most_similar(&strings, None, 100),
			Some("America/Los_Angeles"),
		);
	}

	#[test]
	fn zero_sample_size_is_handled() {
		let strings = vec![
			"America/Los_Angeles",
			"America/Los_Angeles",
		];

		assert_eq!(
			most_similar(&strings, None, 0),
			Some("America/Los_Angeles"),
		);
	}

	#[test]
	fn identical_strings_return_a_valid_candidate() {
		let strings = vec![
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angeles",
		];

		let result = most_similar(&strings, None, 3);

		assert!(strings.contains(&result.unwrap()));
	}

	#[test]
	fn medoid_prefers_most_similar_string() {
		let strings = vec![
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angelos",
			"America/New_York",
		];

		assert_eq!(
			most_similar(&strings, None, strings.len()),
			Some("America/Los_Angeles"),
		);
	}

	#[test]
	fn tie_breaker_prefers_matching_string() {
		let strings = vec![
			"America/Los_Angeles",
			"America/New_York",
		];

		let result = most_similar(
			&strings,
			Some("America/New_York"),
			1,
		);

		assert_eq!(result, Some("America/New_York"));
	}

	#[test]
	fn tie_breaker_is_ignored_without_a_tie() {
		let strings = vec![
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/Los_Angeles",
			"America/New_York",
		];

		assert_eq!(
			most_similar(
				&strings,
				Some("America/New_York"),
				strings.len(),
			),
			Some("America/Los_Angeles"),
		);
	}

	#[test]
	fn deterministic_sampling() {
		let strings = vec![
			"America/Los_Angeles",
			"America/New_York",
			"America/Chicago",
			"America/Denver",
			"America/Los_Angeles",
			"America/Los_Angeles",
		];

		let first = most_similar(&strings, None, 3);
		let second = most_similar(&strings, None, 3);

		assert_eq!(first, second);
	}

	#[test]
	fn supports_string_types() {
		let strings = vec![
			String::from("America/Los_Angeles"),
			String::from("America/Los_Angeles"),
			String::from("America/New_York"),
		];

		assert_eq!(
			most_similar(&strings, None, strings.len()),
			Some("America/Los_Angeles"),
		);
	}
}
