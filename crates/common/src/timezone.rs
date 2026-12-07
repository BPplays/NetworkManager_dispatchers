
#[derive(Debug, thiserror::Error)]
pub enum TimezoneError {
	#[error("Invalid or unavailable TZDB timezone: {value}")]
	InvalidTzdb {
		value: String,
		#[source]
		source: jiff::Error,
	},

	#[error("Invalid POSIX timezone: {value}")]
	InvalidPosix {
		value: String,
		#[source]
		source: jiff::Error,
	},
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TzdbTimezone(String);

impl TzdbTimezone {
	pub fn new(
		value: String,
	) -> Result<Self, TimezoneError> {

		jiff::tz::TimeZone::get(value.as_str())
			.map_err(|source| TimezoneError::InvalidTzdb {
				value: value.clone(),
				source,
			})?;

		Ok(Self(value))
	}
}


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PosixTimezone(String);

impl PosixTimezone {
	pub fn new(
		value: String,
	) -> Result<Self, TimezoneError> {

		jiff::tz::TimeZone::posix(value.as_str())
			.map_err(|source| TimezoneError::InvalidPosix {
				value: value.clone(),
				source,
			})?;


		Ok(Self(value))
	}
}

macro_rules! impl_string_newtype {
	($($ty:ty),+ $(,)?) => {
		$(
			impl $ty {
				pub fn as_str(&self) -> &str {
					&self.0
				}
			}

			impl AsRef<str> for $ty {
				fn as_ref(&self) -> &str {
					self.as_str()
				}
			}

			impl serde::Serialize for $ty {
				fn serialize<S>(
					&self,
					serializer: S,
				) -> Result<S::Ok, S::Error>
				where
					S: serde::Serializer,
				{
					serializer.serialize_str(self.as_str())
				}
			}

			impl<'de> serde::Deserialize<'de> for $ty {
				fn deserialize<D>(
					deserializer: D,
				) -> Result<Self, D::Error>
				where
					D: serde::Deserializer<'de>,
				{
					let value =
						<String as serde::Deserialize>::deserialize(deserializer)?;

					Self::new(value)
						.map_err(serde::de::Error::custom)
				}
			}
		)+
	};
}

impl_string_newtype!(
	TzdbTimezone,
	PosixTimezone,
);

#[derive(
	Debug,
	Clone,
	PartialEq,
	Eq,
	Hash,
	serde::Serialize,
	serde::Deserialize,
)]
#[serde(tag = "kind", content = "value")]
pub enum DhcpTimezone {
	TZDB(TzdbTimezone),
	Posix(PosixTimezone),
}

#[derive(
	Debug,
	Clone,
	PartialEq,
	Eq,
	Hash,
	serde::Serialize,
	serde::Deserialize,
)]
pub struct InterfaceTimezone {
	pub version: u32,
	pub interface: String,
	// pub dhcp_timezone: DhcpTimezone,
	pub tzdb_timezone: Option<TzdbTimezone>,
	pub posix_timezone: Option<PosixTimezone>,
	pub expires: jiff::Timestamp,
}






use thiserror::Error;

use tzif_codec::{
	TzifBuilder,
	TzifBuildError,
	Version,
};

use std::collections::HashMap;

use jiff::{
    Timestamp,
    tz::{Dst, TimeZone},
};

use tzif_codec::{
    DataBlock,
    LocalTimeType,
    TzifFile,
	TzifError,
};


#[derive(Debug, thiserror::Error)]
pub enum TzifGenerationError {
    #[error("invalid POSIX timezone rule: {0}")]
    Posix(#[from] jiff::Error),

    #[error("failed to create TZif file: {0}")]
    Tzif(#[from] TzifError),

    #[error(
        "timezone abbreviation {0:?} cannot be represented as a portable TZif designation"
    )]
    InvalidDesignation(String),

    #[error("too many local-time types for TZif")]
    TooManyLocalTimeTypes,

    #[error("too many TZif designation strings")]
    TooManyDesignations,

    #[error("Jiff returned non-increasing timezone transitions")]
    NonIncreasingTransitions,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct TimeTypeKey {
    abbreviation: String,
    offset_seconds: i32,
    is_dst: bool,
}

impl TimeTypeKey {
    fn new(
        abbreviation: &str,
        offset_seconds: i32,
        is_dst: bool,
    ) -> Self {
        Self {
            abbreviation: abbreviation.to_owned(),
            offset_seconds,
            is_dst,
        }
    }
}

/// Validate a timezone abbreviation for portable TZif output.
///
/// RFC 9636 requires portable designations to contain 3–6 ASCII
/// alphanumeric characters, '+' or '-'.
fn validate_designation(
    abbreviation: &str,
) -> Result<(), TzifGenerationError> {
    let bytes = abbreviation.as_bytes();

    let valid = (3..=6).contains(&bytes.len())
        && bytes.iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(*byte, b'+' | b'-')
        })
        // "-00" has a special meaning in TZif: unspecified local time.
        && abbreviation != "-00";

    if !valid {
        return Err(
            TzifGenerationError::InvalidDesignation(
                abbreviation.to_owned(),
            ),
        );
    }

    Ok(())
}

/// Add a local-time type if it has not already been added.
///
/// Returns the TZif local-time type index.
fn intern_local_time_type(
    key: TimeTypeKey,
    local_time_types: &mut Vec<LocalTimeType>,
    designations: &mut Vec<u8>,
    designation_indices: &mut HashMap<String, u8>,
    type_indices: &mut HashMap<TimeTypeKey, u8>,
) -> Result<u8, TzifGenerationError> {
    if let Some(&index) = type_indices.get(&key) {
        return Ok(index);
    }

    validate_designation(&key.abbreviation)?;

    // Find or add the abbreviation to the designation table.
    let designation_index =
        if let Some(&index) = designation_indices.get(&key.abbreviation) {
            index
        } else {
            let index = u8::try_from(designations.len())
                .map_err(|_| {
                    TzifGenerationError::TooManyDesignations
                })?;

            designations.extend_from_slice(
                key.abbreviation.as_bytes(),
            );
            designations.push(0);

            designation_indices.insert(
                key.abbreviation.clone(),
                index,
            );

            index
        };

    // A transition type index is a u8, so indices 0 through 255
    // are available.
    let type_index = u8::try_from(local_time_types.len())
        .map_err(|_| {
            TzifGenerationError::TooManyLocalTimeTypes
        })?;

    local_time_types.push(LocalTimeType {
        utc_offset: key.offset_seconds,
        is_dst: key.is_dst,
        designation_index,
    });

    type_indices.insert(key, type_index);

    Ok(type_index)
}

/// Construct a TZif data block from local-time types and transitions.
fn make_data_block(
    local_time_types: &[LocalTimeType],
    designations: &[u8],
    transition_times: Vec<i64>,
    transition_types: Vec<u8>,
) -> DataBlock {
    let mut block = DataBlock::new(
        local_time_types.to_vec(),
        designations.to_vec(),
    );

    block.transition_times = transition_times;
    block.transition_types = transition_types;

    block
}

/// Generate a TZif v3 file from a POSIX timezone rule.
///
/// All transitions within Jiff's supported timestamp range are
/// generated explicitly. The POSIX rule is also retained as the
/// TZif footer so readers can continue applying the recurring rule
/// beyond the generated range.
pub fn posix_rule_to_tzif(
    posix_tz: &PosixTimezone,
) -> Result<Vec<u8>, TzifGenerationError> {
    // Let Jiff handle POSIX parsing and rule interpretation.
    let timezone = TimeZone::posix(posix_tz.as_str())?;

    let mut local_time_types = Vec::new();
    let mut designations = Vec::new();

    let mut designation_indices = HashMap::new();
    let mut type_indices = HashMap::new();

    // The first TZif local-time type applies before the first
    // transition. Use the actual state at Jiff's minimum timestamp.
    let initial_info = timezone.to_offset_info(Timestamp::MIN);

    let initial_key = TimeTypeKey::new(
        initial_info.abbreviation(),
        initial_info.offset().seconds(),
        initial_info.dst() == Dst::Yes,
    );

    let initial_type_index = intern_local_time_type(
        initial_key,
        &mut local_time_types,
        &mut designations,
        &mut designation_indices,
        &mut type_indices,
    )?;

    debug_assert_eq!(initial_type_index, 0);

    let mut transition_times = Vec::new();
    let mut transition_types = Vec::new();

    // Generate all transitions from Timestamp::MIN onwards.
    //
    // Jiff returns transitions in strictly increasing order.
    for transition in timezone.following(Timestamp::MIN) {
        let timestamp = transition.timestamp();

        if timestamp > Timestamp::MAX {
            break;
        }

        let timestamp_seconds = timestamp.as_second();

        if let Some(&previous) = transition_times.last() {
            if timestamp_seconds <= previous {
                return Err(
                    TzifGenerationError::NonIncreasingTransitions,
                );
            }
        }

        let key = TimeTypeKey::new(
            transition.abbreviation(),
            transition.offset().seconds(),
            transition.dst() == Dst::Yes,
        );

        let type_index = intern_local_time_type(
            key,
            &mut local_time_types,
            &mut designations,
            &mut designation_indices,
            &mut type_indices,
        )?;

        transition_times.push(timestamp_seconds);
        transition_types.push(type_index);
    }

    // Build the version 1 compatibility block.
    //
    // TZif v1 only supports signed 32-bit transition timestamps.
    // Keep the corresponding contiguous subset of transitions.
    let mut v1_transition_times = Vec::new();
    let mut v1_transition_types = Vec::new();

    for (&timestamp, &type_index) in transition_times
        .iter()
        .zip(&transition_types)
    {
        if i32::try_from(timestamp).is_ok() {
            v1_transition_times.push(timestamp);
            v1_transition_types.push(type_index);
        }
    }

    let v1 = make_data_block(
        &local_time_types,
        &designations,
        v1_transition_times,
        v1_transition_types,
    );

    let v3 = make_data_block(
        &local_time_types,
        &designations,
        transition_times,
        transition_types,
    );

    // A fixed-offset rule does not need a footer. With no transitions
    // and an empty footer, TZif readers use local-time type zero.
    //
    // For DST rules, retain the original POSIX string. It describes
    // transitions after the final explicitly generated transition.
    let footer = if timezone.following(Timestamp::MIN).next().is_none() {
        String::new()
    } else {
        posix_tz.as_str().to_owned()
    };

    let tzif = TzifFile::v3(v1, v3, footer);

    Ok(tzif.to_bytes()?)
}




#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_posix_rule_to_tzif() {
		let tz = PosixTimezone::new(
			"PST8PDT,M3.2.0/2:00:00,M11.1.0/2:00:00".into(),
		).unwrap();
		let _ = posix_rule_to_tzif(&tz).unwrap();
	}
	#[test]
	fn generated_tzif_matches_posix_rules() {
		let rule = PosixTimezone::new(
			"PST8PDT,M3.2.0/2,M11.1.0/2".into(),
		).unwrap();

		let bytes = posix_rule_to_tzif(&rule).unwrap();

		let expected = TimeZone::posix(rule.as_str()).unwrap();

		let actual = TimeZone::tzif(
			"America/Los_Angeles",
			&bytes,
		)
		.unwrap();

		let samples = [
			"2025-01-15T12:00:00Z",
			"2025-03-09T09:59:59Z",
			"2025-03-09T10:00:00Z",
			"2025-07-15T12:00:00Z",
			"2025-11-02T08:59:59Z",
			"2025-11-02T09:00:00Z",
		];

		for sample in samples {
			let timestamp: Timestamp = sample.parse().unwrap();

			let expected_info = expected.to_offset_info(timestamp);
			let actual_info = actual.to_offset_info(timestamp);

			assert_eq!(
				expected_info.offset(),
				actual_info.offset(),
				"{sample}",
			);

			assert_eq!(
				expected_info.dst(),
				actual_info.dst(),
				"{sample}",
			);

			assert_eq!(
				expected_info.abbreviation(),
				actual_info.abbreviation(),
				"{sample}",
			);
		}
	}

}


