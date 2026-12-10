use std::collections::HashMap;

use jiff::{
	civil::date,
	tz::{Dst, TimeZone},
	Timestamp,
};
use tzif_codec::{DataBlock, LocalTimeType, TzifError, TzifFile};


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
	pub version: u64,
	pub interface: String,
	// pub dhcp_timezone: DhcpTimezone,
	pub dhcp_tzdb_timezone: Option<TzdbTimezone>,
	pub dhcp_posix_timezone: Option<PosixTimezone>,
	pub wifi_posix_timezone: Option<PosixTimezone>,
	pub expires: jiff::Timestamp,
}






/// TZif stuff


const FIRST_EXPLICIT_YEAR: i16 = 1900;
const MIN_LAST_EXPLICIT_YEAR: i32 = 2100;
const FUTURE_YEARS: i32 = 100;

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

	#[error("timezone transition {0} is not aligned to a whole second")]
	SubsecondTransition(Timestamp),
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct TimeTypeKey {
	abbreviation: String,
	offset_seconds: i32,
	is_dst: bool,
}

impl TimeTypeKey {
	fn new(abbreviation: &str, offset_seconds: i32, is_dst: bool) -> Self {
		Self {
			abbreviation: abbreviation.to_owned(),
			offset_seconds,
			is_dst,
		}
	}
}

/// Return the last calendar year whose transitions should be serialized.
///
/// The explicit range always includes at least 2100 and extends through the
/// current UTC year plus 100 years, whichever is later.
fn last_explicit_year(current_utc_year: i16) -> i32 {
	(i32::from(current_utc_year) + FUTURE_YEARS).max(MIN_LAST_EXPLICIT_YEAR)
}

fn current_utc_year() -> i16 {
	Timestamp::now()
		.to_zoned_datetime(TimeZone::UTC)
		.year()
}

/// Return the exclusive end of the explicit transition range.
///
/// The complete `last_explicit_year` is included. If the requested end would
/// exceed Jiff's supported calendar range, use `Timestamp::MAX` instead.
fn explicit_end_timestamp(
	current_utc_year: i16,
) -> Result<Timestamp, TzifGenerationError> {
	let exclusive_end_year = last_explicit_year(current_utc_year) + 1;

	if exclusive_end_year > 9999 {
		return Ok(Timestamp::MAX);
	}

	let end = date(exclusive_end_year as i16, 1, 1)
		.to_zoned_datetime(TimeZone::UTC)?
		.timestamp();

	Ok(end)
}

/// Validate a timezone abbreviation for portable TZif output.
///
/// RFC 9636's portable designation form is 3–6 ASCII alphanumeric
/// characters, `+`, or `-`. `-00` is reserved to indicate unspecified local
/// time, so it is rejected for ordinary POSIX timezone abbreviations.
fn validate_designation(
	abbreviation: &str,
) -> Result<(), TzifGenerationError> {
	let bytes = abbreviation.as_bytes();

	let valid = (3..=6).contains(&bytes.len())
		&& bytes.iter().all(|byte| {
			byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'-')
		})
		&& abbreviation != "-00";

	if !valid {
		return Err(TzifGenerationError::InvalidDesignation(
			abbreviation.to_owned(),
		));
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

	let designation_index = if let Some(&index) =
		designation_indices.get(&key.abbreviation)
	{
		index
	} else {
		let index = u8::try_from(designations.len())
			.map_err(|_| TzifGenerationError::TooManyDesignations)?;

		designations.extend_from_slice(key.abbreviation.as_bytes());
		designations.push(0);

		designation_indices.insert(key.abbreviation.clone(), index);
		index
	};

	// A transition type index is a u8, so indices 0 through 255 are valid.
	let type_index = u8::try_from(local_time_types.len())
		.map_err(|_| TzifGenerationError::TooManyLocalTimeTypes)?;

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
/// Explicit transitions are generated from 1900 through the later of:
///
/// - the end of the year 2100; or
/// - the end of the calendar year 100 years after the current UTC year.
///
/// The POSIX rule is retained in the TZif footer so that readers can continue
/// applying the recurring rule after the final explicit transition.
///
/// The v1 compatibility block is built with its own local-time type table.
/// Its type zero describes the state immediately before the first timestamp
/// representable by a signed 32-bit transition time. The v2/v3 block's type
/// zero instead describes the state immediately before the 1900 start date.
pub fn posix_rule_to_tzif(
	posix_tz: &PosixTimezone,
) -> Result<Vec<u8>, TzifGenerationError> {
	let timezone = TimeZone::posix(posix_tz.as_str())?;

	let start = date(FIRST_EXPLICIT_YEAR, 1, 1)
		.to_zoned_datetime(TimeZone::UTC)?
		.timestamp();
	let start_cursor = Timestamp::from_second(start.as_second() - 1)?;
	let end = explicit_end_timestamp(current_utc_year())?;

	// Build the v2/v3 block's local-time type table. Per TZif, type zero
	// applies before the first explicit transition.
	let mut local_time_types = Vec::new();
	let mut designations = Vec::new();
	let mut designation_indices = HashMap::new();
	let mut type_indices = HashMap::new();

	let initial_info = timezone.to_offset_info(start_cursor);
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
	let mut transition_keys = Vec::new();

	// The cursor is one second before the start, so a transition exactly at
	// 1900-01-01T00:00:00Z is included by `following`.
	for transition in timezone.following(start_cursor) {
		let timestamp = transition.timestamp();

		if timestamp >= end {
			break;
		}
		if timestamp < start {
			continue;
		}
		if timestamp.subsec_nanosecond() != 0 {
			return Err(TzifGenerationError::SubsecondTransition(timestamp));
		}

		let timestamp_seconds = timestamp.as_second();
		if let Some(&previous) = transition_times.last() {
			if timestamp_seconds <= previous {
				return Err(TzifGenerationError::NonIncreasingTransitions);
			}
		}

		let key = TimeTypeKey::new(
			transition.abbreviation(),
			transition.offset().seconds(),
			transition.dst() == Dst::Yes,
		);

		let type_index = intern_local_time_type(
			key.clone(),
			&mut local_time_types,
			&mut designations,
			&mut designation_indices,
			&mut type_indices,
		)?;

		transition_times.push(timestamp_seconds);
		transition_types.push(type_index);
		transition_keys.push(key);
	}

	// Build the v1 compatibility block with a separate type table. Its
	// representable transition range starts at i32::MIN, so determine the
	// applicable pre-first-transition type at i32::MIN - 1.
	let v1_initial_timestamp =
		Timestamp::from_second(i64::from(i32::MIN) - 1)?;
	let v1_initial_info = timezone.to_offset_info(v1_initial_timestamp);
	let v1_initial_key = TimeTypeKey::new(
		v1_initial_info.abbreviation(),
		v1_initial_info.offset().seconds(),
		v1_initial_info.dst() == Dst::Yes,
	);

	let mut v1_local_time_types = Vec::new();
	let mut v1_designations = Vec::new();
	let mut v1_designation_indices = HashMap::new();
	let mut v1_type_indices = HashMap::new();

	intern_local_time_type(
		v1_initial_key,
		&mut v1_local_time_types,
		&mut v1_designations,
		&mut v1_designation_indices,
		&mut v1_type_indices,
	)?;

	let mut v1_transition_times = Vec::new();
	let mut v1_transition_types = Vec::new();

	for (&timestamp, key) in transition_times.iter().zip(&transition_keys) {
		if timestamp < i64::from(i32::MIN)
			|| timestamp > i64::from(i32::MAX)
		{
			continue;
		}

		let type_index = intern_local_time_type(
			key.clone(),
			&mut v1_local_time_types,
			&mut v1_designations,
			&mut v1_designation_indices,
			&mut v1_type_indices,
		)?;

		v1_transition_times.push(timestamp);
		v1_transition_types.push(type_index);
	}

	let v1 = make_data_block(
		&v1_local_time_types,
		&v1_designations,
		v1_transition_times,
		v1_transition_types,
	);

	let v3 = make_data_block(
		&local_time_types,
		&designations,
		transition_times,
		transition_types,
	);

	// A fixed-offset rule needs no footer. For a rule with transitions,
	// the POSIX footer supplies recurring behavior after the last explicit
	// transition (and all behavior if the block has no transitions).
	let footer = if timezone.to_fixed_offset().is_ok() {
		String::new()
	} else {
		posix_tz.as_str().to_owned()
	};

	Ok(TzifFile::v3(v1, v3, footer).to_bytes()?)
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

	fn block_abbreviation<'a>(block: &'a DataBlock, type_index: usize) -> &'a str {
		let local_type = &block.local_time_types[type_index];
		let start = usize::from(local_type.designation_index);
		let remaining = &block.designations[start..];
		let end = remaining
			.iter()
			.position(|&byte| byte == 0)
			.expect("NUL-terminated TZif designation");
		std::str::from_utf8(&remaining[..end]).unwrap()
	}

	fn assert_same_rules_at(
		expected: &TimeZone,
		actual: &TimeZone,
		timestamp: Timestamp,
	) {
		let expected_info = expected.to_offset_info(timestamp);
		let actual_info = actual.to_offset_info(timestamp);

		assert_eq!(
			expected_info.offset(),
			actual_info.offset(),
			"offset mismatch at {timestamp}",
		);
		assert_eq!(
			expected_info.dst(),
			actual_info.dst(),
			"DST mismatch at {timestamp}",
		);
		assert_eq!(
			expected_info.abbreviation(),
			actual_info.abbreviation(),
			"abbreviation mismatch at {timestamp}",
		);
	}

	#[test]
	fn future_horizon_is_2100_or_100_years_from_now_whichever_is_later() {
		assert_eq!(last_explicit_year(1990), 2100);
		assert_eq!(last_explicit_year(2000), 2100);
		assert_eq!(last_explicit_year(2026), 2126);
		assert_eq!(last_explicit_year(2100), 2200);
		assert_eq!(last_explicit_year(2201), 2301);

		let expected_end = date(2127, 1, 1)
			.to_zoned_datetime(TimeZone::UTC)
			.unwrap()
			.timestamp();
		assert_eq!(explicit_end_timestamp(2026).unwrap(), expected_end);
	}

	#[test]
	fn generated_tzif_has_bounded_transition_count_and_valid_v1_subset() {
		let rule = PosixTimezone::new(
			"PST8PDT,M3.2.0/2,M11.1.0/2".into(),
		).unwrap();

		let bytes = posix_rule_to_tzif(&rule).unwrap();
		let parsed = TzifFile::parse(&bytes).unwrap();
		let v3 = parsed.v2_plus.as_ref().expect("expected TZif v3 block");

		let horizon_year = last_explicit_year(current_utc_year());
		let covered_years =
			usize::try_from(horizon_year - i32::from(FIRST_EXPLICIT_YEAR) + 1)
				.unwrap();
		// This POSIX rule has two transitions per year. The small allowance
		// covers transitions whose rule time crosses a calendar-year edge.
		let maximum_expected = covered_years * 2 + 4;

		assert!(
			v3.transition_times.len() <= maximum_expected,
			"unexpected transition count: {} (limit {})",
			v3.transition_times.len(),
			maximum_expected,
		);

		let expected_v1_times: Vec<i64> = v3
			.transition_times
			.iter()
			.copied()
			.filter(|timestamp| {
				*timestamp >= i64::from(i32::MIN)
					&& *timestamp <= i64::from(i32::MAX)
			})
			.collect();

		assert_eq!(parsed.v1.transition_times, expected_v1_times);
		assert_eq!(
			parsed.v1.transition_times.len(),
			parsed.v1.transition_types.len(),
		);
		assert_eq!(
			v3.transition_times.len(),
			v3.transition_types.len(),
		);

		// The two data blocks have different type-zero semantics: the v1
		// block starts immediately before i32::MIN, while the v3 block starts
		// immediately before 1900-01-01.
		let expected = TimeZone::posix(rule.as_str()).unwrap();
		let v1_before = Timestamp::from_second(i64::from(i32::MIN) - 1).unwrap();
		let v1_info = expected.to_offset_info(v1_before);
		let v1_type_zero = &parsed.v1.local_time_types[0];
		assert_eq!(v1_type_zero.utc_offset, v1_info.offset().seconds());
		assert_eq!(v1_type_zero.is_dst, v1_info.dst() == Dst::Yes);
		assert_eq!(block_abbreviation(&parsed.v1, 0), v1_info.abbreviation());

		let start = date(FIRST_EXPLICIT_YEAR, 1, 1)
			.to_zoned_datetime(TimeZone::UTC)
			.unwrap()
			.timestamp();
		let v3_before = Timestamp::from_second(start.as_second() - 1).unwrap();
		let v3_info = expected.to_offset_info(v3_before);
		let v3_type_zero = &v3.local_time_types[0];
		assert_eq!(v3_type_zero.utc_offset, v3_info.offset().seconds());
		assert_eq!(v3_type_zero.is_dst, v3_info.dst() == Dst::Yes);
		assert_eq!(block_abbreviation(v3, 0), v3_info.abbreviation());
	}

	#[test]
	fn generated_tzif_matches_posix_rules_in_past_and_future() {
		let rule = PosixTimezone::new(
			"PST8PDT,M3.2.0/2,M11.1.0/2".into(),
		).unwrap();

		let bytes = posix_rule_to_tzif(&rule).unwrap();
		let expected = TimeZone::posix(rule.as_str()).unwrap();
		let actual = TimeZone::tzif("America/Los_Angeles", &bytes).unwrap();

		let samples = [
			"1900-01-01T00:00:00Z",
			"2025-01-15T12:00:00Z",
			"2025-03-09T09:59:59Z",
			"2025-03-09T10:00:00Z",
			"2025-07-15T12:00:00Z",
			"2025-11-02T08:59:59Z",
			"2025-11-02T09:00:00Z",
			"2100-07-15T12:00:00Z",
		];

		for sample in samples {
			let timestamp: Timestamp = sample.parse().unwrap();
			assert_same_rules_at(&expected, &actual, timestamp);
		}

		// Verify that the TZif footer continues the POSIX rule beyond the
		// final year serialized in the explicit transition table.
		let last_year = last_explicit_year(current_utc_year());
		let footer_test_year = last_year + 2;
		if footer_test_year <= 9999 {
			for month in [1, 4, 7, 11, 12] {
				let timestamp = date(footer_test_year as i16, month, 15)
					.at(12, 0, 0, 0)
					.to_zoned_datetime(TimeZone::UTC)
					.unwrap()
					.timestamp();

				assert_same_rules_at(&expected, &actual, timestamp);
			}
		}

		let parsed = TzifFile::parse(&bytes).unwrap();
		assert_eq!(parsed.footer.as_deref(), Some(rule.as_str()));
	}


	#[test]
	fn generated_tzif_fixed_offset_preserves_offset_without_transitions() {
		for (posix, expected_offset_seconds) in [
			("UTC0", 0_i32),
			("UTC-5", 5 * 60 * 60),
		] {
			let rule = PosixTimezone::new(posix.into()).unwrap();
			let bytes = posix_rule_to_tzif(&rule).unwrap();

			let parsed = TzifFile::parse(&bytes).unwrap();
			let v3 = parsed.v2_plus
				.as_ref()
				.expect("expected TZif v3 block");

			assert!(v3.transition_times.is_empty(), "{posix}");
			assert!(v3.transition_types.is_empty(), "{posix}");

			let actual = TimeZone::tzif("Etc/Fixed", &bytes).unwrap();
			let expected = TimeZone::posix(posix).unwrap();

			for timestamp in [
				Timestamp::UNIX_EPOCH,
				Timestamp::now(),
				"2200-06-01T12:00:00Z".parse().unwrap(),
			] {
				assert_eq!(
					actual.to_offset(timestamp).seconds(),
					expected_offset_seconds,
					"unexpected generated offset for {posix} at {timestamp}",
				);

				assert_eq!(
					actual.to_offset(timestamp),
					expected.to_offset(timestamp),
					"generated offset differs from POSIX rule {posix} at {timestamp}",
				);
			}
		}
	}
}



