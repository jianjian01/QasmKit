//! Independent terminal measurements share a shot index and classical record.
use crate::{
    Amplitude, ExecutionPlan, ResourceEstimate, RunOptions, SamplingAlgorithm, SimError, State,
    budget::dimension, draw::uniform,
};

#[derive(Debug)]
pub(crate) struct Component {
    pub width: usize,
    pub stream: u32,
    pub gates: Vec<usize>,
    pub writes: Vec<(usize, usize)>,
}

struct Table<'a> {
    component: &'a Component,
    cdf: Vec<f64>,
}

fn observed(components: &[Component]) -> impl Iterator<Item = &Component> {
    components.iter().filter(|c| !c.writes.is_empty())
}

pub(crate) fn estimate(
    e: ResourceEstimate,
    plan: &ExecutionPlan,
    width: usize,
    shots: usize,
) -> Result<ResourceEstimate, SimError> {
    let full = estimate_tables(e, &plan.components, &plan.gates, width, shots, false)?;
    if full.peak_bytes <= full.limits.max_bytes {
        return Ok(full);
    }
    // Project only under memory pressure. This changes CDF ordering for
    // non-contiguous readouts, so metadata distinguishes the two paths.
    let small = estimate_tables(e, &plan.components, &plan.gates, width, shots, true)?;
    Ok(if small.peak_bytes < full.peak_bytes {
        small
    } else {
        full
    })
}

fn estimate_tables(
    mut e: ResourceEstimate,
    components: &[Component],
    gates: &[crate::kernel::Kernel],
    width: usize,
    shots: usize,
    marginal: bool,
) -> Result<ResourceEstimate, SimError> {
    let headers = std::alloc::Layout::array::<Table>(observed(components).count())
        .map_err(|_| SimError::Overflow)?;
    let mut tables = headers.size() as u128;
    let mut peak = tables;
    let mut work = e.execution_work as u128 + 2 * components.len() as u128;
    for c in observed(components) {
        let (len, bytes) = dimension(c.width, e.precision)?;
        let len = len as u128;
        let passes = c
            .gates
            .iter()
            .map(|&i| gates[i].passes() as u128)
            .sum::<u128>();
        if c.writes
            .iter()
            .any(|&(q, bit)| q >= c.width || bit >= width)
        {
            return Err(SimError::Invalid("invalid component measurement"));
        }
        // Only the current state overlaps the growing prefix of retained CDFs.
        let measured = c.writes.len();
        let project = marginal && measured < c.width;
        let bins = if project { 1u128 << measured } else { len };
        tables += bins * size_of::<f64>() as u128;
        if project {
            work += len * (measured as u128 + 1) + 2 * bins;
        }
        peak = peak.max(tables + bytes as u128);
        e.state_bytes = e.state_bytes.max(bytes);
        // Zero initialization, gate passes and dispatches, norm check, CDF,
        // then one random draw, binary search and scatter per shot.
        work += len * (passes + 3)
            + c.gates.len() as u128
            + shots as u128 * (1 + c.width as u128 + c.writes.len() as u128);
        if work > u64::MAX as u128 {
            return Err(SimError::Overflow);
        }
    }
    e.measurement_bytes = tables.try_into().map_err(|_| SimError::Overflow)?;
    e.peak_bytes = (e.peak_bytes as u128 + peak)
        .try_into()
        .map_err(|_| SimError::Overflow)?;
    e.execution_work = work.try_into().map_err(|_| SimError::Overflow)?;
    e.algorithm = Some(if marginal {
        SamplingAlgorithm::ComponentMarginals
    } else {
        SamplingAlgorithm::Components
    });
    Ok(e)
}

impl Table<'_> {
    fn scatter(&self, seed: u64, shot: u64, words: &mut [u64]) {
        let last = self.cdf.len() - 1;
        let total = self.cdf[last];
        let u = uniform(seed, shot, self.component.stream, 0);
        let threshold = (u * total).min(total.next_down());
        let basis = self.cdf[..last].partition_point(|&weight| weight <= threshold);
        let projected = self.cdf.len() < 1usize << self.component.width;
        for (i, &(q, bit)) in self.component.writes.iter().enumerate() {
            let q = if projected { i } else { q };
            let word = &mut words[bit / 64];
            let shift = bit % 64;
            *word = (*word & !(1u64 << shift)) | (((basis >> q) & 1) as u64) << shift;
        }
    }
}

pub(crate) fn run<A: Amplitude>(
    plan: &ExecutionPlan,
    run: &RunOptions,
    estimate: ResourceEstimate,
    words: &mut [u64],
    mut emit: impl FnMut(&[u64]) -> Result<(), SimError>,
) -> Result<(), SimError> {
    let mut tables = Vec::new();
    tables.try_reserve_exact(observed(&plan.components).count())?;
    for component in observed(&plan.components) {
        let mut state = State::<A>::allocate_zero(component.width, estimate.limits)?;
        for &index in &component.gates {
            state.execute(&plan.gates[index]);
        }
        state.check_norm(state.executed)?;
        let mut cdf = Vec::new();
        let mut total = 0.;
        if estimate.algorithm == Some(SamplingAlgorithm::ComponentMarginals)
            && component.writes.len() < component.width
        {
            let bins = 1usize << component.writes.len();
            cdf.try_reserve_exact(bins)?;
            cdf.resize(bins, 0.);
            for (basis, z) in state.amplitudes().iter().enumerate() {
                let mut key = 0;
                for (i, &(q, _)) in component.writes.iter().enumerate() {
                    key |= ((basis >> q) & 1) << i;
                }
                cdf[key] += z.norm_squared();
            }
            for x in &mut cdf {
                total += *x;
                *x = total;
            }
        } else {
            cdf.try_reserve_exact(state.amplitudes().len())?;
            for z in state.amplitudes() {
                total += z.norm_squared();
                cdf.push(total);
            }
        }
        tables.push(Table { component, cdf });
    }
    for shot in 0..run.shots {
        words.fill(0);
        for table in &tables {
            table.scatter(run.seed, shot, words);
        }
        emit(words)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(width: usize) -> Component {
        Component {
            width,
            stream: 1,
            gates: vec![],
            writes: vec![(0, 0)],
        }
    }

    #[test]
    fn peak_tracks_live_prefix_and_skips_unobserved_state() {
        let mut unused = component(usize::MAX);
        unused.writes.clear();
        let components = [component(4), unused, component(1)];
        let e =
            estimate_tables(ResourceEstimate::default(), &components, &[], 1, 10, false).unwrap();
        let headers = 2 * size_of::<Table>() as u64;
        assert_eq!(e.state_bytes, 16 * 16);
        assert_eq!(e.measurement_bytes, headers + 18 * 8);
        assert_eq!(e.peak_bytes, headers + 16 * (16 + 8));
        assert!(
            estimate_tables(ResourceEstimate::default(), &components, &[], 0, 10, false).is_err()
        );
        let base = ResourceEstimate {
            execution_work: u64::MAX,
            ..Default::default()
        };
        assert!(matches!(
            estimate_tables(base, &components, &[], 1, 10, false),
            Err(SimError::Overflow)
        ));
    }

    #[test]
    fn independent_streams_share_shot_numbers() {
        let a = component(1);
        let mut b = component(1);
        b.stream = 2;
        b.writes = vec![(0, 1)];
        let tables = [&a, &b].map(|component| Table {
            component,
            cdf: vec![0.5, 1.],
        });
        let mut seen = [false; 4];
        for shot in 0..128 {
            let mut words = [0];
            for table in &tables {
                table.scatter(0, shot, &mut words);
            }
            let mut reverse = [0];
            for table in tables.iter().rev() {
                table.scatter(0, shot, &mut reverse);
            }
            assert_eq!(words, reverse);
            seen[words[0] as usize] = true;
        }
        assert_eq!(seen, [true; 4]);
    }

    #[test]
    fn scatter_preserves_correlations_and_overwrites_zero_across_words() {
        let mut c = component(2);
        c.writes = vec![(0, 63), (0, 64), (1, 65)];
        let table = Table {
            component: &c,
            cdf: vec![0., 1., 1., 1.],
        };
        let mut words = [1, 2];
        table.scatter(123, 42, &mut words);
        assert_eq!(words, [1 | 1 << 63, 1]);
    }
}
