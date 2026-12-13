use crate::SimError;

/// Maps packed measurement keys to positions in the caller's counts vector.
pub(crate) struct Histogram(Storage);

enum Storage {
    Single,
    Dense {
        slots: Vec<usize>,
        next: usize,
    },
    Sparse {
        keys: Vec<usize>,
        branches: Vec<Branch>,
        root: usize,
    },
}

// Branches use plain indices, leaves use complemented indices into keys.
// Vec's byte limit ensures the two ranges are disjoint.
struct Branch {
    mask: usize,
    children: [usize; 2],
}

impl Branch {
    fn side(&self, key: usize) -> usize {
        usize::from(key & self.mask != 0)
    }
}

impl Histogram {
    fn domain(bits: usize) -> Result<usize, SimError> {
        1usize
            .checked_shl(bits.try_into().map_err(|_| SimError::Overflow)?)
            .ok_or(SimError::Overflow)
    }

    pub(crate) fn bytes(bits: usize, shots: usize) -> Result<u64, SimError> {
        let domain = Self::domain(bits)?;
        if domain == 1 || shots == 0 {
            return Ok(0);
        }
        let slots = std::alloc::Layout::array::<usize>(domain.min(shots))
            .map_err(|_| SimError::Overflow)?;
        let branches = if domain > shots {
            std::alloc::Layout::array::<Branch>(shots - 1)
                .map_err(|_| SimError::Overflow)?
                .size()
        } else {
            0
        };
        u64::try_from(
            slots
                .size()
                .checked_add(branches)
                .ok_or(SimError::Overflow)?,
        )
        .map_err(|_| SimError::Overflow)
    }

    pub(crate) fn new(bits: usize, shots: usize) -> Result<Self, SimError> {
        Self::bytes(bits, shots)?;
        let domain = Self::domain(bits)?;
        Ok(Self(if domain == 1 || shots == 0 {
            Storage::Single
        } else if domain <= shots {
            let mut slots = Vec::new();
            slots.try_reserve_exact(domain)?;
            slots.resize(domain, usize::MAX);
            Storage::Dense { slots, next: 0 }
        } else {
            let mut keys = Vec::new();
            let mut branches = Vec::new();
            keys.try_reserve_exact(shots)?;
            branches.try_reserve_exact(shots - 1)?;
            Storage::Sparse {
                keys,
                branches,
                root: !0,
            }
        }))
    }

    /// Called at most `shots` times with keys fitting the configured width.
    pub(crate) fn index(&mut self, key: usize) -> usize {
        let (keys, branches, root) = match &mut self.0 {
            Storage::Single => return 0,
            Storage::Dense { slots, next } => {
                let slot = &mut slots[key];
                if *slot == usize::MAX {
                    *slot = *next;
                    *next += 1;
                }
                return *slot;
            }
            Storage::Sparse {
                keys,
                branches,
                root,
            } => (keys, branches, root),
        };
        if keys.is_empty() {
            keys.push(key);
            return 0;
        }

        let mut node = *root;
        while let Some(branch) = branches.get(node) {
            node = branch.children[branch.side(key)];
        }
        let diff = keys[!node] ^ key;
        if diff == 0 {
            return !node;
        }

        // Splice above the first less significant split. Masks strictly
        // decrease along a path, bounding both walks by the key width.
        let mask = 1usize << diff.ilog2();
        let mut subtree = *root;
        let mut parent = None;
        while let Some(branch) = branches.get(subtree) {
            if branch.mask < mask {
                break;
            }
            let side = branch.side(key);
            parent = Some((subtree, side));
            subtree = branch.children[side];
        }
        let index = keys.len();
        keys.push(key);
        let mut branch = Branch {
            mask,
            children: [subtree; 2],
        };
        branch.children[branch.side(key)] = !index;
        match parent {
            Some((node, side)) => branches[node].children[side] = branches.len(),
            None => *root = branches.len(),
        }
        branches.push(branch);
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_seen_order_survives_splits_at_every_depth() {
        for bits in [8, 9, usize::BITS as usize - 1] {
            let mut histogram = Histogram::new(bits, 512).unwrap();
            for i in 0..512usize {
                let key = (i % 256).reverse_bits() >> (usize::BITS as usize - bits);
                assert_eq!(histogram.index(key), i % 256);
            }
        }
    }

    #[test]
    fn sparse_relinks_subtrees_and_reuses_leaf_indices() {
        let mut histogram = Histogram::new(5, 14).unwrap();
        let keys = [2, 3, 18, 6, 4, 1, 17];
        for (i, key) in keys.into_iter().enumerate() {
            assert_eq!(histogram.index(key), i);
        }
        for (i, key) in keys.into_iter().enumerate().rev() {
            assert_eq!(histogram.index(key), i);
        }
    }

    #[test]
    fn buffer_sizes_and_overflow() {
        assert_eq!(Histogram::bytes(0, usize::MAX).unwrap(), 0);
        assert_eq!(Histogram::new(0, 3).unwrap().index(0), 0);
        assert_eq!(Histogram::bytes(8, 0).unwrap(), 0);
        let word = size_of::<usize>() as u64;
        assert_eq!(Histogram::bytes(2, 4).unwrap(), 4 * word);
        assert_eq!(Histogram::bytes(2, 3).unwrap(), 9 * word);
        let width = usize::BITS as usize;
        assert!(matches!(
            Histogram::bytes(width, 1),
            Err(SimError::Overflow)
        ));
        for shots in [usize::MAX, usize::MAX / 8] {
            assert!(matches!(
                Histogram::new(width - 1, shots),
                Err(SimError::Overflow)
            ));
        }
    }
}
