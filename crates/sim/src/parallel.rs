//! Scope workers to one evolution and share the state without a second buffer.
use crate::{Amplitude, ResourceEstimate, SimError, budget::thread_cap, kernel::Kernel};
use std::{
    sync::{Barrier, Mutex, OnceLock},
    thread,
};

const MIN_AMPLITUDES: u64 = 1 << 16;
const STACK_BYTES: usize = 256 << 10;

// Even a four-qubit gate spanning four high bits must leave at least
// one independent group of tiles per worker.
fn tile_count(threads: usize) -> usize {
    16 * threads.next_power_of_two()
}

pub(crate) fn configure(estimate: &mut ResourceEstimate, gates: &[Kernel]) {
    if gates.iter().all(Kernel::is_identity) {
        return;
    }
    let len = estimate.state_bytes / estimate.precision.bytes();
    let cap = thread_cap(estimate.limits);
    // Static readout tables and results are allocated after the team exits.
    let evolution = estimate.plan_bytes + estimate.state_bytes;
    let available = estimate.limits.max_bytes.saturating_sub(evolution);
    for threads in (2..=cap).rev() {
        let bytes = (tile_count(threads) * size_of::<Mutex<&mut [u8]>>()) as u64;
        if len >= MIN_AMPLITUDES * threads as u64 && bytes <= available {
            estimate.threads = threads;
            estimate.worker_bytes = bytes;
            estimate.peak_bytes = estimate.peak_bytes.max(evolution + bytes);
            break;
        }
    }
}

pub(crate) fn execute<A: Amplitude>(
    state: &mut [A],
    gates: &[Kernel],
    threads: usize,
) -> Result<usize, SimError> {
    if gates.iter().all(Kernel::is_identity) {
        return Ok(1);
    }
    if threads <= 1 || state.len() < tile_count(threads) {
        for gate in gates {
            gate.apply(state);
        }
        return Ok(1);
    }

    let count = tile_count(threads);
    let width = state.len() / count;
    let mut tiles = Vec::new();
    tiles.try_reserve_exact(count)?;
    tiles.extend(state.chunks_exact_mut(width).map(Mutex::new));

    // Publish the actual team size only after spawning. A failed spawn
    // cannot strand other workers at an oversized barrier.
    let team = OnceLock::<(usize, Barrier)>::new();
    let run = |id| {
        let (workers, barrier) = team.wait();
        for gate in gates {
            if gate.is_identity() {
                continue;
            }
            let mask = gate.mask() / width;
            let mut base = 0;
            let mut owner = 0;
            while base < count {
                if owner == id {
                    match mask.count_ones() {
                        0 => gate.apply(&mut tiles[base].lock().unwrap_or_else(|e| e.into_inner())),
                        1 => apply_group::<_, 2>(gate, &tiles, base, mask, width),
                        2 => apply_group::<_, 4>(gate, &tiles, base, mask, width),
                        3 => apply_group::<_, 8>(gate, &tiles, base, mask, width),
                        _ => apply_group::<_, 16>(gate, &tiles, base, mask, width),
                    }
                }
                // Enumerate bases with all occupied tile bits clear.
                base = ((base | mask) + 1) & !mask;
                owner = (owner + 1) % workers;
            }
            barrier.wait();
        }
    };
    thread::scope(|scope| {
        let mut workers = 1;
        for id in 1..threads {
            if thread::Builder::new()
                .stack_size(STACK_BYTES)
                .spawn_scoped(scope, move || run(id))
                .is_err()
            {
                break;
            }
            workers += 1;
        }
        team.get_or_init(|| (workers, Barrier::new(workers)));
        run(0);
        Ok(workers)
    })
}

fn apply_group<A: Amplitude, const N: usize>(
    gate: &Kernel,
    tiles: &[Mutex<&mut [A]>],
    base: usize,
    mask: usize,
    width: usize,
) {
    // Each group belongs to one worker for this gate. Lock in ascending
    // subset order, which is also the order expected by the kernel.
    let mut bits: usize = 0;
    let mut guards: [_; N] = std::array::from_fn(|_| {
        let tile = &tiles[base | bits];
        bits = bits.wrapping_sub(mask) & mask;
        tile.lock().unwrap_or_else(|e| e.into_inner())
    });
    let mut slices = guards.each_mut().map(|guard| &mut ***guard);
    gate.apply_tiles(&mut slices, mask * width);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Complex, Complex32};
    use qasmkit_ir::StandardGate::*;

    #[test]
    fn identities_skip_workers_but_global_phases_still_execute() {
        let mut state = [Complex::ONE; 64];
        let id = Kernel::new(Rzz, &[0.0], &[0, 5], 6).unwrap();
        assert_eq!(
            execute(&mut state, std::slice::from_ref(&id), 2).unwrap(),
            1
        );
        let phase = Kernel::new(GPhase, &[0.5], &[], 6).unwrap();
        execute(&mut state, &[id, phase], 2).unwrap();
        assert_eq!(state, [Complex::new(0.5_f64.cos(), 0.5_f64.sin()); 64]);
    }

    #[test]
    fn mixed_tile_groups_match_serial_execution() {
        let gates = [
            (H, vec![0]),
            (H, vec![10]),
            (Cx, vec![10, 1]),
            (Swap, vec![9, 10]),
            (Cswap, vec![10, 0, 8]),
            (Ccx, vec![8, 9, 10]),
            (Ryy, vec![10, 2]),
            (Rxx, vec![7, 10]),
            (Cz, vec![7, 6]),
        ]
        .map(|(gate, targets)| {
            Kernel::new(gate, &vec![0.37; gate.num_params()], &targets, 11).unwrap()
        });
        compare::<Complex>(&gates);
        compare::<Complex32>(&gates);
    }

    #[test]
    fn dense_gate_across_four_tile_bits_matches_serial() {
        let mut budget = crate::Budget::new(&Default::default(), Default::default());
        for targets in [[7, 8, 9, 10], [0, 3, 8, 10]] {
            let mut gates: Vec<_> = (0..32)
                .map(|i| Kernel::new(Ryy, &[0.23], &[targets[i % 3], targets[3]], 11).unwrap())
                .collect();
            assert_eq!(Kernel::fuse_suffix(&mut gates, 0, &mut budget).unwrap(), 31);
            compare::<Complex>(&gates);
            compare::<Complex32>(&gates);
        }
    }

    fn compare<A: Amplitude>(gates: &[Kernel]) {
        let input: Vec<_> = (0..2048)
            .map(|i| A::narrow(Complex::new(i as f64, (i % 19) as f64)))
            .collect();
        let mut expected = input.clone();
        execute(&mut expected, gates, 1).unwrap();
        for workers in [2, 3, 4] {
            let mut actual = input.clone();
            execute(&mut actual, gates, workers).unwrap();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn budgets_account_for_tile_storage_and_allow_serial_fallback() {
        let gates = [Kernel::new(H, &[], &[0], 17).unwrap()];
        let mut e = ResourceEstimate {
            threads: 1,
            ..ResourceEstimate::default()
        };
        e.limits.max_threads = 2;
        e.state_bytes = 2 * MIN_AMPLITUDES * e.precision.bytes();
        e.peak_bytes = e.state_bytes;
        e.limits.max_bytes = e.peak_bytes;
        configure(&mut e, &gates);
        assert_eq!(
            (e.threads, e.worker_bytes, e.peak_bytes),
            (1, 0, e.state_bytes)
        );
        let bytes = (tile_count(2) * size_of::<Mutex<&mut [Complex]>>()) as u64;
        e.limits.max_bytes += bytes;
        configure(&mut e, &gates);
        assert_eq!(e.threads, thread_cap(e.limits));
        assert_eq!(e.worker_bytes, if e.threads == 2 { bytes } else { 0 });
        assert_eq!(e.peak_bytes, e.state_bytes + e.worker_bytes);
    }
}
