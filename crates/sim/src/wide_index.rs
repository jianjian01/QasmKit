use crate::{BitString, SimError};
use std::cmp::Ordering;

// No Vec<Node> can reach this index.
const EMPTY: usize = usize::MAX;

struct Node {
    children: [usize; 2],
    height: usize,
}

/// AVL tree over keys owned by counts. Rotations only change links, so each
/// node's position remains the key's first-occurrence index.
pub(crate) struct WideIndex {
    root: usize,
    nodes: Vec<Node>,
}

impl WideIndex {
    pub(crate) fn bytes(keys: usize) -> Result<u64, SimError> {
        std::alloc::Layout::array::<Node>(keys)
            .map(|layout| layout.size() as u64)
            .map_err(|_| SimError::Overflow)
    }

    pub(crate) fn new(keys: usize) -> Result<Self, SimError> {
        Self::bytes(keys)?;
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(keys)?;
        Ok(Self { root: EMPTY, nodes })
    }

    /// The caller appends a new key immediately when the result is counts.len().
    pub(crate) fn index(&mut self, counts: &[(BitString, u64)], words: &[u64]) -> usize {
        debug_assert_eq!(self.nodes.len(), counts.len());
        let (root, index) = self.insert(self.root, counts, words);
        self.root = root;
        index
    }

    // Recursion is bounded by the AVL height, even for sorted input.
    fn insert(
        &mut self,
        root: usize,
        counts: &[(BitString, u64)],
        words: &[u64],
    ) -> (usize, usize) {
        if root == EMPTY {
            let index = self.nodes.len();
            self.nodes.push(Node {
                children: [EMPTY; 2],
                height: 1,
            });
            return (index, index);
        }
        let side = match words.cmp(counts[root].0.words()) {
            Ordering::Equal => return (root, root),
            Ordering::Less => 0,
            Ordering::Greater => 1,
        };
        let (child, index) = self.insert(self.nodes[root].children[side], counts, words);
        if index < counts.len() {
            return (root, index);
        }
        self.nodes[root].children[side] = child;
        let other = 1 - side;
        if self.height(child) > self.height(self.nodes[root].children[other]) + 1 {
            let grandchildren = self.nodes[child].children;
            if self.height(grandchildren[other]) > self.height(grandchildren[side]) {
                self.nodes[root].children[side] = self.promote(child, other);
            }
            (self.promote(root, side), index)
        } else {
            self.refresh(root);
            (root, index)
        }
    }

    fn height(&self, node: usize) -> usize {
        if node == EMPTY {
            0
        } else {
            self.nodes[node].height
        }
    }

    fn refresh(&mut self, node: usize) {
        let [left, right] = self.nodes[node].children;
        self.nodes[node].height = 1 + self.height(left).max(self.height(right));
    }

    fn promote(&mut self, root: usize, side: usize) -> usize {
        let child = self.nodes[root].children[side];
        self.nodes[root].children[side] = self.nodes[child].children[1 - side];
        self.nodes[child].children[1 - side] = root;
        self.refresh(root);
        self.refresh(child);
        child
    }
}
