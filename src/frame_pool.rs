//! Reusable RGBA frame buffers.
//!
//! Camera and remote-video frames used to allocate and release a multi-megabyte
//! `Vec<u8>` for every frame. Allocating and freeing those buffers on different
//! threads made glibc grow one 64 MB arena per thread and keep the freed pages
//! resident. `Bytes::from_owner` lets `iced::widget::image::Handle` own a
//! buffer that returns itself to this pool when the last clone is dropped.
use bytes::Bytes;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

const MAX_POOL_BYTES: usize = 96 * 1024 * 1024;
const MAX_PER_SIZE: usize = 8;

struct Pool {
    free: HashMap<usize, Vec<Vec<u8>>>,
    bytes: usize,
}

struct BufferPool {
    inner: Mutex<Pool>,
}

static POOL: OnceLock<Arc<BufferPool>> = OnceLock::new();

fn pool() -> &'static Arc<BufferPool> {
    POOL.get_or_init(|| {
        Arc::new(BufferPool {
            inner: Mutex::new(Pool {
                free: HashMap::new(),
                bytes: 0,
            }),
        })
    })
}

/// Take a buffer with exactly `len` bytes, reusing a recycled one when
/// available. Contents are not cleared; callers fill the whole buffer.
pub(crate) fn acquire(len: usize) -> Vec<u8> {
    if len > 0 {
        let pool = pool();
        let mut guard = pool.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = guard.free.get_mut(&len) {
            if let Some(buffer) = bucket.pop() {
                guard.bytes = guard.bytes.saturating_sub(len);
                return buffer;
            }
        }
    }
    vec![0u8; len]
}

pub(crate) fn recycle(buffer: Vec<u8>) {
    let len = buffer.len();
    if len == 0 || len > MAX_POOL_BYTES {
        return;
    }
    let pool = pool();
    let mut guard = pool.inner.lock().unwrap_or_else(|e| e.into_inner());
    if guard.bytes.saturating_add(len) > MAX_POOL_BYTES {
        return;
    }
    if guard.free.get(&len).map_or(0, Vec::len) >= MAX_PER_SIZE {
        return;
    }
    guard.bytes += len;
    guard.free.entry(len).or_default().push(buffer);
}

/// Wrap pixels in a `Bytes` that returns its `Vec` to the pool when the last
/// `image::Handle` clone is dropped.
pub(crate) fn bytes_from_vec(pixels: Vec<u8>) -> Bytes {
    Bytes::from_owner(PooledPixels {
        pixels: Some(pixels),
    })
}

struct PooledPixels {
    pixels: Option<Vec<u8>>,
}

impl AsRef<[u8]> for PooledPixels {
    fn as_ref(&self) -> &[u8] {
        self.pixels.as_deref().unwrap_or(&[])
    }
}

impl Drop for PooledPixels {
    fn drop(&mut self) {
        if let Some(pixels) = self.pixels.take() {
            recycle(pixels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooled_frames_recycle_only_after_the_last_clone_drops() {
        let len = 2_222_223;
        let mut buffer = acquire(len);
        buffer[0] = 7;
        let pointer = buffer.as_ptr();
        let bytes = bytes_from_vec(buffer);
        let clone = bytes.clone();
        drop(bytes);
        let fresh = acquire(len);
        assert_ne!(fresh.as_ptr(), pointer, "the clone still owns the buffer");
        recycle(fresh);
        drop(clone);
        let reused = acquire(len);
        assert_eq!(reused.as_ptr(), pointer, "the last drop returns the buffer");
        assert_eq!(reused.len(), len);
        recycle(reused);
    }
}
