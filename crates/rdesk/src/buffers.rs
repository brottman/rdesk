//! Small bounded pool of reusable RGBA frame buffers.
//!
//! The H.264 decode worker writes decoded frames into pooled buffers, and the
//! UI returns replaced canvases and discarded crop buffers so high-resolution
//! sessions do not repeatedly allocate multi-megabyte vectors.

use std::sync::Mutex;

const MAX_BUFFERS: usize = 4;
const MAX_POOL_BYTES: usize = 64 * 1024 * 1024;
const MIN_BUFFER_BYTES: usize = 16 * 1024;

pub struct BufferPool {
    buffers: Mutex<Vec<Vec<u8>>>,
}

impl Default for BufferPool {
    fn default() -> Self {
        Self::new()
    }
}

impl BufferPool {
    pub fn new() -> Self {
        Self {
            buffers: Mutex::new(Vec::new()),
        }
    }

    /// Take a zero-filled buffer of `len` bytes, reusing a cached allocation
    /// when one is large enough.
    pub fn take(&self, len: usize) -> Vec<u8> {
        let mut buffers = self.lock();
        let mut selected = None;
        if let Some(index) = buffers
            .iter()
            .position(|buffer| buffer.capacity() >= len)
        {
            selected = Some(buffers.swap_remove(index));
        } else if let Some(buffer) = buffers.pop() {
            selected = Some(buffer);
        }
        drop(buffers);
        let mut buffer = selected.unwrap_or_default();
        buffer.clear();
        buffer.resize(len, 0);
        buffer
    }

    /// Return a buffer for reuse. Tiny buffers are ignored so crop decode
    /// scratch allocations do not crowd out full-frame canvases.
    pub fn release(&self, buffer: Vec<u8>) {
        if buffer.capacity() < MIN_BUFFER_BYTES {
            return;
        }
        let mut buffers = self.lock();
        let mut total: usize = buffers.iter().map(Vec::capacity).sum();
        if buffers.len() >= MAX_BUFFERS {
            let Some((index, _)) = buffers
                .iter()
                .enumerate()
                .min_by_key(|(_, existing)| existing.capacity())
            else {
                return;
            };
            if buffers[index].capacity() >= buffer.capacity() {
                return;
            }
            total = total.saturating_sub(buffers[index].capacity());
            buffers.swap_remove(index);
        }
        if total.saturating_add(buffer.capacity()) > MAX_POOL_BYTES {
            return;
        }
        buffers.push(buffer);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Vec<u8>>> {
        self.buffers.lock().unwrap_or_else(|err| err.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_a_buffer_of_matching_size() {
        let pool = BufferPool::new();
        let mut buffer = pool.take(64 * 1024);
        buffer.fill(7);
        let ptr = buffer.as_ptr();
        let capacity = buffer.capacity();
        pool.release(buffer);

        let reused = pool.take(64 * 1024);
        assert_eq!(reused.len(), 64 * 1024);
        assert_eq!(reused.as_ptr(), ptr);
        assert_eq!(reused.capacity(), capacity);
        assert!(reused.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn chooses_the_smallest_buffer_that_fits() {
        let pool = BufferPool::new();
        let mut small = pool.take(32 * 1024);
        let small_ptr = small.as_ptr();
        small.clear();
        let mut large = pool.take(128 * 1024);
        let large_ptr = large.as_ptr();
        large.clear();
        pool.release(small);
        pool.release(large);

        let chosen = pool.take(64 * 1024);
        assert_eq!(chosen.as_ptr(), large_ptr);
        assert_ne!(chosen.as_ptr(), small_ptr);
    }

    #[test]
    fn ignores_tiny_buffers_and_caps_stored_entries() {
        let pool = BufferPool::new();
        pool.release(vec![0u8; 1024]);
        assert!(pool.lock().is_empty());

        for _ in 0..(MAX_BUFFERS + 3) {
            pool.release(Vec::with_capacity(64 * 1024));
        }
        let buffers = pool.lock();
        assert!(buffers.len() <= MAX_BUFFERS);
        let bytes: usize = buffers.iter().map(Vec::capacity).sum();
        assert!(bytes <= MAX_POOL_BYTES);
    }
}
