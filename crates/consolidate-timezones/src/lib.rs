use strsim::jaro_winkler;
use std::collections::HashMap;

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
			most_similar(&strings, None, strings.len()),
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
			most_similar(&strings, None, strings.len() * 100),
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

		let result = most_similar(&strings, None, strings.len());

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
			strings.len(),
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
