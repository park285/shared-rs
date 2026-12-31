use super::*;

impl Readers {
    pub fn open_count(&self) -> usize {
        let pool = self.lock();
        pool.idle.len() + pool.leased
    }
}
