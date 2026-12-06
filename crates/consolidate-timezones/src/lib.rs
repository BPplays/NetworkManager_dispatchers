use strsim::jaro_winkler;
use std::collections::HashMap;

struct Unique<'a> {
	value: &'a str,
	frequency: usize,
	last_index: usize,
}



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

    // Compress duplicate strings into unique candidates.
    let mut unique: Vec<Unique<'_>> = Vec::new();
    let mut unique_indices: HashMap<&str, usize> = HashMap::new();

    for (original_index, string) in strings.iter().enumerate() {
        let value = string.as_ref();

        if let Some(&index) = unique_indices.get(value) {
            unique[index].frequency += 1;
            unique[index].last_index = original_index;
        } else {
            let index = unique.len();

            unique.push(Unique {
                value,
                frequency: 1,
                last_index: original_index,
            });

            unique_indices.insert(value, index);
        }
    }

    // All candidates are identical.
    if unique.len() == 1 {
        return Some(unique[0].value);
    }

    let sample_size = sample_size.max(1).min(strings.len());

    // Calculate the frequency of each unique string
    // within the selected sample.
    let sample_frequencies: Vec<usize> =
        if sample_size == strings.len() {
            unique.iter()
                .map(|entry| entry.frequency)
                .collect()
        } else {
            let mut frequencies = vec![0usize; unique.len()];

            // Select evenly distributed original indices.
            for i in 0..sample_size {
                let original_index =
                    i * strings.len() / sample_size;

                let value = strings[original_index].as_ref();

                let unique_index = *unique_indices
                    .get(value)
                    .expect("sampled string must exist");

                frequencies[unique_index] += 1;
            }

            frequencies
        };

    let mut best_index = 0;
    let mut best_similarity = f64::NEG_INFINITY;
    let mut tied = Vec::new();

    // Calculate weighted average similarity for each
    // unique candidate against the sampled strings.
    for (index, candidate) in unique.iter().enumerate() {
        let mut total_similarity = 0.0;

        for (sample_index, &frequency) in
            sample_frequencies.iter().enumerate()
        {
            if frequency == 0 {
                continue;
            }

            total_similarity +=
                jaro_winkler(
                    candidate.value,
                    unique[sample_index].value,
                ) * frequency as f64;
        }

        let similarity =
            total_similarity / sample_size as f64;

        if similarity > best_similarity + TIE_EPSILON {
            best_similarity = similarity;
            best_index = index;

            tied.clear();
            tied.push(index);
        } else if (similarity - best_similarity).abs()
            <= TIE_EPSILON
        {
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
                        unique[a].value,
                    )
                    .total_cmp(
                        &jaro_winkler(
                            tie_breaker,
                            unique[b].value,
                        ),
                    )
                    // Preserve original ordering when
                    // tie-breaker similarities are equal.
                    .then_with(|| {
                        unique[a].last_index
                            .cmp(&unique[b].last_index)
                    })
                })?;
        }
    }

    Some(unique[best_index].value)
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
