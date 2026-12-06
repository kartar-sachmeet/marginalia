//! Snapshot-based undo/redo. Pages are small (a few thousand points), so whole-page
//! snapshots are simpler and safer than inverse operations.

const MAX_UNDO_STEPS: usize = 100;

pub struct History<T: Clone> {
    undo: Vec<T>,
    redo: Vec<T>,
}

impl<T: Clone> Default for History<T> {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new() }
    }
}

impl<T: Clone> History<T> {
    /// Call before mutating, with the state as it was.
    pub fn record(&mut self, before: &T) {
        self.undo.push(before.clone());
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &mut T) -> bool {
        let Some(previous) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(current, previous));
        true
    }

    pub fn redo(&mut self, current: &mut T) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(current, next));
        true
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_then_redo_round_trips() {
        let mut history = History::default();
        let mut state = vec![1];
        history.record(&state);
        state.push(2);
        assert!(history.undo(&mut state));
        assert_eq!(state, vec![1]);
        assert!(history.redo(&mut state));
        assert_eq!(state, vec![1, 2]);
        assert!(!history.redo(&mut state));
    }
}
