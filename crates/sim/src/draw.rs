use crate::{Amplitude, RunOptions, SimError, State};

pub(crate) const SORT_BYTES: usize = size_of::<(f64, usize)>() + size_of::<usize>();

/// Joint sampling algorithm selected for a run.
///
/// Reported in [`crate::ResourceEstimate::algorithm`] and
/// [`crate::SampleMetadata::algorithm`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamplingAlgorithm {
    /// Execute one independent state-vector trajectory per shot.
    Trajectory,
    /// Execute one independent packed Clifford stabilizer tableau per shot.
    Stabilizer,
    /// Sample terminal Clifford measurements from one reference tableau
    /// projection (enabled by [`crate::CompileOptions::stabilizer_joint`]).
    StabilizerJoint,
    /// Sample disconnected static components independently using full component
    /// CDF tables (enabled by [`crate::CompileOptions::split_components`]).
    Components,
    /// Like [`Self::Components`], projecting each component onto its observed
    /// qubits under memory pressure.
    ComponentMarginals,
    /// No observable measurement writes; emits an all-zero bitstring for every
    /// shot without allocating a state vector.
    Constant,
    /// Draw directly from a cumulative distribution table over all basis states.
    FullCdf,
    /// Project probabilities onto observed qubits before building a smaller CDF.
    MarginalCdf,
    /// Scan the state vector once per batch of sorted random thresholds to stay
    /// within tight memory budgets.
    Sorted {
        /// Maximum number of thresholds retained simultaneously in one batch.
        batch_size: usize,
    },
}

// philox4x32-10-v1. The counter is independent of scheduling and batch size.
fn philox(seed: u64, shot: u64, stream: u32, event: u32) -> [u32; 4] {
    let mut key = [seed as u32, (seed >> 32) as u32];
    let mut counter = [shot as u32, (shot >> 32) as u32, stream, event];
    for _ in 0..10 {
        let left = 0xd251_1f53 * u64::from(counter[0]);
        let right = 0xcd9e_8d57 * u64::from(counter[2]);
        counter = [
            (right >> 32) as u32 ^ counter[1] ^ key[0],
            right as u32,
            (left >> 32) as u32 ^ counter[3] ^ key[1],
            left as u32,
        ];
        key[0] = key[0].wrapping_add(0x9e37_79b9);
        key[1] = key[1].wrapping_add(0xbb67_ae85);
    }
    counter
}

pub(crate) fn uniform(seed: u64, shot: u64, stream: u32, event: u32) -> f64 {
    let [a, b, ..] = philox(seed, shot, stream, event);
    let bits = (u64::from(a) << 32) | u64::from(b);
    (bits >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

/// Consume one event from the whole-state stream. A wider cursor lets
/// event u32::MAX be used once without wrapping back to event zero.
pub(crate) fn next_event(seed: u64, shot: u64, cursor: &mut u64) -> Result<f64, SimError> {
    let id = u32::try_from(*cursor).map_err(|_| SimError::Overflow)?;
    *cursor += 1;
    Ok(uniform(seed, shot, 0, id))
}

fn threshold(seed: u64, shot: usize, total: f64) -> f64 {
    (uniform(seed, shot as u64, 0, 0) * total).min(total.next_down())
}

fn project(index: usize, qubits: &[usize]) -> usize {
    qubits
        .iter()
        .enumerate()
        .fold(0, |value, (bit, q)| value | (((index >> q) & 1) << bit))
}

// The caller validates qubits, shots, and scratch space before evolution.
pub(crate) fn draw<A: Amplitude>(
    state: &State<A>,
    qubits: &[usize],
    run: &RunOptions,
    algorithm: SamplingAlgorithm,
    mut emit: impl FnMut(usize, usize) -> Result<(), SimError>,
) -> Result<(), SimError> {
    let shots = usize::try_from(run.shots).map_err(|_| SimError::Overflow)?;
    let amplitudes = state.amplitudes();
    match algorithm {
        SamplingAlgorithm::Trajectory
        | SamplingAlgorithm::StabilizerJoint
        | SamplingAlgorithm::Stabilizer
        | SamplingAlgorithm::Components
        | SamplingAlgorithm::ComponentMarginals => {
            return Err(SimError::Invalid("expected joint sampling algorithm"));
        }
        SamplingAlgorithm::Constant => {
            for shot in 0..shots {
                emit(shot, 0)?;
            }
        }
        SamplingAlgorithm::Sorted { batch_size } => {
            if batch_size == 0 {
                return Err(SimError::Invalid("empty sampling batch"));
            }
            // Match the accumulation order of the scan, including rounding.
            let total = amplitudes.iter().fold(0., |sum, z| sum + z.norm_squared());
            let mut thresholds = Vec::new();
            let mut results = Vec::new();
            thresholds.try_reserve_exact(batch_size)?;
            results.try_reserve_exact(batch_size)?;
            results.resize(batch_size, 0);
            for start in (0..shots).step_by(batch_size) {
                let len = batch_size.min(shots - start);
                thresholds.clear();
                thresholds.extend((0..len).map(|i| (threshold(run.seed, start + i, total), i)));
                thresholds.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let mut cumulative = 0.;
                let mut basis = 0;
                for &(target, i) in &thresholds {
                    while cumulative <= target {
                        cumulative += amplitudes[basis].norm_squared();
                        basis += 1;
                    }
                    results[i] = project(basis - 1, qubits);
                }
                for (i, &result) in results[..len].iter().enumerate() {
                    emit(start + i, result)?;
                }
            }
        }
        SamplingAlgorithm::FullCdf | SamplingAlgorithm::MarginalCdf => {
            let marginal = algorithm == SamplingAlgorithm::MarginalCdf;
            let len = if marginal {
                1usize << qubits.len()
            } else {
                amplitudes.len()
            };
            let mut cdf = Vec::new();
            cdf.try_reserve_exact(len)?;
            let mut total = 0.;
            if marginal {
                cdf.resize(len, 0.);
                for (basis, z) in amplitudes.iter().enumerate() {
                    cdf[project(basis, qubits)] += z.norm_squared();
                }
                for weight in &mut cdf {
                    total += *weight;
                    *weight = total;
                }
            } else {
                for z in amplitudes {
                    total += z.norm_squared();
                    cdf.push(total);
                }
            }
            for shot in 0..shots {
                let target = threshold(run.seed, shot, total);
                // The last entry is the total, strictly above every threshold.
                let index = cdf[..len - 1].partition_point(|&weight| weight <= target);
                emit(
                    shot,
                    if marginal {
                        index
                    } else {
                        project(index, qubits)
                    },
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_ir::StandardGate::{Cx, H, X};

    #[test]
    fn philox_known_answers() {
        assert_eq!(
            philox(0, 0, 0, 0),
            [0x6627e8d5, 0xe169c58d, 0xbc57ac4c, 0x9b00dbd8]
        );
        assert_eq!(&philox(42, 0, 1, 0)[..2], &[0x02933769, 0x2051e913]);
        assert_eq!(&philox(42, 0, 2, 0)[..2], &[0x65fe70a6, 0x852e5866]);
        assert_eq!(
            philox(u64::MAX, u64::MAX, u32::MAX, u32::MAX),
            [0x408f276d, 0x41c83b0e, 0xa20bc7c6, 0x6d5451fd]
        );
        let mut counts = [0; 4];
        for shot in 0..4096 {
            let low = usize::from(uniform(42, shot, 1, 0) >= 0.5);
            let high = usize::from(uniform(42, shot, 2, 0) >= 0.5);
            counts[low | high << 1] += 1;
        }
        assert_eq!(counts, [1016, 984, 1045, 1051]);
    }

    #[test]
    fn event_cursor_never_reuses_a_counter() {
        let mut cursor = u64::from(u32::MAX);
        assert_eq!(
            next_event(42, 7, &mut cursor).unwrap(),
            uniform(42, 7, 0, u32::MAX)
        );
        assert!(matches!(
            next_event(42, 7, &mut cursor),
            Err(SimError::Overflow)
        ));
    }

    #[test]
    fn joint_outcomes_preserve_projection_and_shot_order() {
        use SamplingAlgorithm::*;
        let mut state = crate::Statevector::zero(4).unwrap();
        state.apply(X, &[], &[3]).unwrap();
        state.apply(H, &[], &[0]).unwrap();
        state.apply(Cx, &[], &[0, 2]).unwrap();
        state.apply(H, &[], &[1]).unwrap();
        let run = RunOptions {
            shots: 257,
            seed: 42,
            ..Default::default()
        };
        let sample = |algorithm| {
            let mut samples = Vec::new();
            draw(&state, &[3, 2, 0], &run, algorithm, |shot, value| {
                assert_eq!(shot, samples.len());
                samples.push(value);
                Ok(())
            })
            .unwrap();
            assert_eq!(samples.len(), 257);
            samples
        };
        let full = sample(FullCdf);
        assert!(full.contains(&1) && full.contains(&7));
        assert!(full.iter().all(|&value| matches!(value, 1 | 7)));
        assert_eq!(sample(MarginalCdf), full);
        for batch_size in [1, 17, 257] {
            assert_eq!(sample(Sorted { batch_size }), full);
        }
        assert_eq!(sample(Constant), vec![0; 257]);
    }

    #[test]
    fn stops_at_first_output_failure() {
        use SamplingAlgorithm::*;
        let state = crate::Statevector::zero(1).unwrap();
        let run = RunOptions {
            shots: 8,
            ..Default::default()
        };
        for algorithm in [FullCdf, MarginalCdf, Sorted { batch_size: 3 }] {
            let mut calls = 0;
            let result = draw(&state, &[0], &run, algorithm, |_, _| {
                calls += 1;
                Err(SimError::Allocation)
            });
            assert!(matches!(result, Err(SimError::Allocation)));
            assert_eq!(calls, 1);
        }
    }
}
