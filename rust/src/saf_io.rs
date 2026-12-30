use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::os::unix::io::{FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::types::{ErrorCode, WarnCode, WarningDto, CHUNK_POOL_SLOTS, CHUNK_SIZE_BYTES};

const ERRNO_EBADF: i32 = 9;
const ERRNO_EACCES: i32 = 13;

#[derive(Debug)]
pub struct OwnedSafPair {
    video_fd: Option<OwnedFd>,
    _sub_fd: Option<OwnedFd>,
    sub_ignored_warning: Option<WarningDto>,
    duplicate_fd: bool,
}

impl OwnedSafPair {
    pub fn adopt(video_fd: i32, sub_fd: i32) -> Self {
        let duplicate_fd = video_fd >= 0 && sub_fd == video_fd;
        // Safety: caller contract guarantees detached raw fds from ParcelFileDescriptor.detachFd().
        // Adopt both descriptors immediately before any validation or early return to prevent leaks.
        // If sub_fd == video_fd >= 0, wrap only once to avoid double-close UB.
        let video = if video_fd >= 0 {
            Some(unsafe { OwnedFd::from_raw_fd(video_fd) })
        } else {
            None
        };
        let sub = if sub_fd >= 0 && !duplicate_fd {
            Some(unsafe { OwnedFd::from_raw_fd(sub_fd) })
        } else {
            None
        };
        let sub_ignored_warning = if video.is_some() && sub.is_some() {
            Some(WarningDto::new(
                WarnCode::WarnSubIgnoredInActive,
                "Subtitles are ignored in Active Increment",
            ))
        } else {
            None
        };
        Self {
            video_fd: video,
            _sub_fd: sub,
            sub_ignored_warning,
            duplicate_fd,
        }
    }

    pub fn sub_ignored_warning(&self) -> Option<&WarningDto> {
        self.sub_ignored_warning.as_ref()
    }

    pub fn into_validated_video_file(
        self,
    ) -> Result<(Arc<File>, u64, Vec<WarningDto>), (ErrorCode, String)> {
        let Self {
            video_fd,
            _sub_fd,
            sub_ignored_warning,
            duplicate_fd,
        } = self;

        // Explicitly close any detached subtitle fd immediately during validation.
        drop(_sub_fd);

        if duplicate_fd {
            return Err((
                ErrorCode::ErrSafFdNotRegular,
                "videoFd and subFd must not be identical".to_string(),
            ));
        }

        let Some(owned) = video_fd else {
            return Err((
                ErrorCode::ErrSafFdNotRegular,
                "videoFd is negative/invalid".to_string(),
            ));
        };

        let file = File::from(owned);
        let meta = file.metadata().map_err(|e| {
            (
                ErrorCode::ErrSafFdNotRegular,
                format!("fstat failed: {e}"),
            )
        })?;
        let size = meta.size();
        if !meta.file_type().is_file() || size == 0 {
            return Err((
                ErrorCode::ErrSafFdNotRegular,
                "videoFd must be a non-empty regular file".to_string(),
            ));
        }

        // Stateless 1-byte probe read to detect unreadable descriptors (e.g. O_WRONLY -> EBADF, EACCES).
        let mut probe = [0u8; 1];
        let n = read_at_retry(&file, &mut probe, 0).map_err(|e| {
            if is_unreadable_fd_error(&e) {
                (
                    ErrorCode::ErrSafFdNotRegular,
                    format!("initial pread failed: {e}"),
                )
            } else {
                (
                    ErrorCode::ErrSafFdNotRegular,
                    format!("initial read error on videoFd: {e}"),
                )
            }
        })?;
        if n == 0 {
            return Err((
                ErrorCode::ErrSafFdNotRegular,
                "videoFd returned unexpected EOF on initial read".to_string(),
            ));
        }

        let mut warnings = Vec::new();
        if let Some(w) = sub_ignored_warning {
            warnings.push(w);
        }
        Ok((Arc::new(file), size, warnings))
    }
}

pub(crate) fn is_unreadable_fd_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(ERRNO_EBADF) | Some(ERRNO_EACCES))
        || err.kind() == io::ErrorKind::PermissionDenied
}

fn read_at_retry(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        let cur_offset = offset.checked_add(total as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "pread offset overflow")
        })?;
        match file.read_at(&mut buf[total..], cur_offset) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

pub struct ChunkPool {
    sem: Arc<Semaphore>,
    buffers: Arc<Mutex<Vec<Box<[u8]>>>>,
}

impl ChunkPool {
    pub fn new() -> Self {
        let mut bufs = Vec::with_capacity(CHUNK_POOL_SLOTS);
        for _ in 0..CHUNK_POOL_SLOTS {
            bufs.push(vec![0u8; CHUNK_SIZE_BYTES].into_boxed_slice());
        }
        Self {
            sem: Arc::new(Semaphore::new(CHUNK_POOL_SLOTS)),
            buffers: Arc::new(Mutex::new(bufs)),
        }
    }

    pub async fn acquire(&self) -> Result<PooledBuffer, io::Error> {
        let permit = self
            .sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::Interrupted, "chunk pool closed"))?;
        let buf = self
            .buffers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_else(|| vec![0u8; CHUNK_SIZE_BYTES].into_boxed_slice());
        Ok(PooledBuffer {
            buf: Some(buf),
            pool: Arc::clone(&self.buffers),
            _permit: permit,
        })
    }

    pub fn available_slots(&self) -> usize {
        self.sem.available_permits()
    }
}

impl Default for ChunkPool {
    fn default() -> Self {
        Self::new()
    }
}

pub struct PooledBuffer {
    buf: Option<Box<[u8]>>,
    pool: Arc<Mutex<Vec<Box<[u8]>>>>,
    // Field order matters: `buf` is returned to `pool` in Drop before `_permit` is released.
    _permit: OwnedSemaphorePermit,
}

impl PooledBuffer {
    pub fn as_slice(&self) -> &[u8] {
        self.buf.as_deref().unwrap_or(&[])
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.buf.as_deref_mut().unwrap_or(&mut [])
    }
}

impl Drop for PooledBuffer {
    fn drop(&mut self) {
        if let Some(buf) = self.buf.take() {
            self.pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(buf);
        }
    }
}

/// Reads directly into an owned `PooledBuffer` on Tokio's blocking pool with zero extra allocation or copy.
pub async fn pread_into_pooled(
    file: Arc<File>,
    offset: u64,
    mut buf: PooledBuffer,
    max_len: usize,
) -> (PooledBuffer, io::Result<usize>) {
    let target_len = max_len.min(buf.as_slice().len());
    if target_len == 0 {
        return (buf, Ok(0));
    }
    match tokio::task::spawn_blocking(move || {
        let res = read_at_retry(&file, &mut buf.as_mut_slice()[..target_len], offset);
        (buf, res)
    })
    .await
    {
        Ok(pair) => pair,
        Err(e) => {
            panic!("spawn_blocking task failed in pread_into_pooled: {e}");
        }
    }
}

/// Stateless `pread64` directly into the caller's slice without an intermediate copy buffer
/// when executed on a multi-threaded Tokio runtime.
pub async fn pread_exact_range(
    file: Arc<File>,
    offset: u64,
    buf: &mut [u8],
) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    let is_multi_thread = tokio::runtime::Handle::try_current()
        .map(|h| matches!(h.runtime_flavor(), tokio::runtime::RuntimeFlavor::MultiThread))
        .unwrap_or(false);

    if is_multi_thread {
        tokio::task::block_in_place(|| read_at_retry(&file, buf, offset))
    } else {
        // Fallback for current_thread runtimes where `block_in_place` would panic.
        let len = buf.len();
        let (res, tmp) = tokio::task::spawn_blocking(move || {
            let mut tmp = vec![0u8; len];
            let r = read_at_retry(&file, &mut tmp, offset);
            (r, tmp)
        })
        .await
        .map_err(|e| io::Error::other(format!("spawn_blocking failed: {e}")))?;
        let n = res?;
        buf[..n].copy_from_slice(&tmp[..n]);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::{Seek, Write};
    use std::os::unix::io::{AsRawFd, IntoRawFd};
    use std::process::{Command, Stdio};
    use tempfile::NamedTempFile;

    fn fd_is_open(raw_fd: i32) -> bool {
        std::fs::metadata(format!("/proc/self/fd/{raw_fd}")).is_ok()
    }

    fn make_temp_file(bytes: &[u8]) -> NamedTempFile {
        let mut tmp = NamedTempFile::new().expect("create temp file");
        if !bytes.is_empty() {
            tmp.write_all(bytes).expect("write temp file");
            tmp.flush().expect("flush temp file");
        }
        tmp
    }

    #[test]
    fn negative_video_fd_closes_sub_fd_without_warning() {
        let sub = make_temp_file(b"WEBVTT\n\n");
        let sub_file = sub.reopen().expect("reopen sub");
        let sub_raw = sub_file.into_raw_fd();
        assert!(fd_is_open(sub_raw));

        let pair = OwnedSafPair::adopt(-1, sub_raw);
        assert!(pair.sub_ignored_warning().is_none());

        let err = pair
            .into_validated_video_file()
            .expect_err("negative video_fd must fail");
        assert_eq!(err.0, ErrorCode::ErrSafFdNotRegular);
        assert!(!fd_is_open(sub_raw), "sub_fd must be closed even when video_fd < 0");
    }

    #[test]
    fn duplicate_video_and_sub_fd_wraps_once_and_fails() {
        let video = make_temp_file(b"0123456789abcdef");
        let video_file = video.reopen().expect("reopen video");
        let raw = video_file.into_raw_fd();
        assert!(fd_is_open(raw));

        let pair = OwnedSafPair::adopt(raw, raw);
        assert!(pair.sub_ignored_warning().is_none());

        let err = pair
            .into_validated_video_file()
            .expect_err("duplicate fd must fail");
        assert_eq!(err.0, ErrorCode::ErrSafFdNotRegular);
        assert!(!fd_is_open(raw), "duplicate fd must be closed once");
    }

    #[test]
    fn non_regular_pipe_fd_is_rejected() {
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn cat for pipe");
        let stdout = child.stdout.take().expect("take stdout pipe");
        let pipe_raw = stdout.into_raw_fd();

        let err = OwnedSafPair::adopt(pipe_raw, -1)
            .into_validated_video_file()
            .expect_err("pipe fd must be rejected");
        assert_eq!(err.0, ErrorCode::ErrSafFdNotRegular);
        assert!(!fd_is_open(pipe_raw));

        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn empty_regular_file_is_rejected() {
        let empty = make_temp_file(b"");
        let raw = empty.reopen().expect("reopen empty").into_raw_fd();

        let err = OwnedSafPair::adopt(raw, -1)
            .into_validated_video_file()
            .expect_err("0-byte file must be rejected");
        assert_eq!(err.0, ErrorCode::ErrSafFdNotRegular);
        assert!(!fd_is_open(raw));
    }

    #[test]
    fn write_only_regular_file_maps_ebadf_to_saf_error() {
        let tmp = make_temp_file(b"hello world");
        let wo = OpenOptions::new()
            .write(true)
            .open(tmp.path())
            .expect("open write-only");
        let raw = wo.into_raw_fd();

        let err = OwnedSafPair::adopt(raw, -1)
            .into_validated_video_file()
            .expect_err("write-only fd must fail initial pread");
        assert_eq!(err.0, ErrorCode::ErrSafFdNotRegular);
        assert!(!fd_is_open(raw));
    }

    #[test]
    fn distinct_valid_sub_fd_emits_warning_and_closes_sub_fd() {
        let video = make_temp_file(b"ftypisom");
        let sub = make_temp_file(b"1\n00:00:00,000 --> 00:00:01,000\nHola\n");
        let video_raw = video.reopen().expect("reopen video").into_raw_fd();
        let sub_raw = sub.reopen().expect("reopen sub").into_raw_fd();

        let (file, size, warnings) = OwnedSafPair::adopt(video_raw, sub_raw)
            .into_validated_video_file()
            .expect("valid video fd with distinct sub_fd must succeed");

        assert_eq!(size, 8);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, WarnCode::WarnSubIgnoredInActive.as_str());
        assert!(!fd_is_open(sub_raw), "sub_fd must be closed during Active Increment");
        assert!(fd_is_open(file.as_raw_fd()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chunk_pool_bounds_to_12_by_256kb_and_returns_on_drop() {
        assert_eq!(CHUNK_POOL_SLOTS, 12);
        assert_eq!(CHUNK_SIZE_BYTES, 262_144);
        assert_eq!(CHUNK_POOL_SLOTS * CHUNK_SIZE_BYTES, 3_145_728);
        assert!(CHUNK_POOL_SLOTS * CHUNK_SIZE_BYTES <= 4 * 1024 * 1024);

        let pool = Arc::new(ChunkPool::new());
        assert_eq!(pool.available_slots(), CHUNK_POOL_SLOTS);

        let mut held = Vec::with_capacity(CHUNK_POOL_SLOTS);
        for _ in 0..CHUNK_POOL_SLOTS {
            let buf = pool.acquire().await.expect("acquire slot");
            assert_eq!(buf.as_slice().len(), CHUNK_SIZE_BYTES);
            held.push(buf);
        }
        assert_eq!(pool.available_slots(), 0);

        let pool_waiter = Arc::clone(&pool);
        let waiter = tokio::spawn(async move {
            let buf = pool_waiter.acquire().await.expect("wait for returned slot");
            assert_eq!(buf.as_slice().len(), CHUNK_SIZE_BYTES);
            buf
        });

        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(!waiter.is_finished(), "13th acquire must wait while all 12 slots are held");

        // Dropping one buffer must unblock the waiter immediately.
        drop(held.pop());
        let acquired = waiter.await.expect("waiter completed");
        assert_eq!(pool.available_slots(), 0);

        drop(acquired);
        drop(held);
        assert_eq!(pool.available_slots(), CHUNK_POOL_SLOTS);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pread_exact_range_and_pooled_are_stateless() {
        let content = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let tmp = make_temp_file(content);
        let raw = tmp.reopen().expect("reopen").into_raw_fd();
        let (file, size, warnings) = OwnedSafPair::adopt(raw, -1)
            .into_validated_video_file()
            .expect("validate");
        assert_eq!(size, content.len() as u64);
        assert!(warnings.is_empty());

        let mut a = [0u8; 6];
        let mut b = [0u8; 8];
        let n_b = pread_exact_range(Arc::clone(&file), 10, &mut b)
            .await
            .expect("read b");
        let n_a = pread_exact_range(Arc::clone(&file), 2, &mut a)
            .await
            .expect("read a");

        assert_eq!(n_b, 8);
        assert_eq!(&b, b"ABCDEFGH");
        assert_eq!(n_a, 6);
        assert_eq!(&a, b"234567");

        // Read past EOF returns short count cleanly.
        let mut tail = [0u8; 16];
        let n_tail = pread_exact_range(Arc::clone(&file), 32, &mut tail)
            .await
            .expect("read tail");
        assert_eq!(n_tail, 4);
        assert_eq!(&tail[..4], b"WXYZ");

        // Verify pooled zero-copy read.
        let pool = ChunkPool::new();
        let buf = pool.acquire().await.expect("acquire");
        let (buf, res) = pread_into_pooled(Arc::clone(&file), 10, buf, 10).await;
        let n_pooled = res.expect("pooled read");
        assert_eq!(n_pooled, 10);
        assert_eq!(&buf.as_slice()[..10], b"ABCDEFGHIJ");
        drop(buf);
        assert_eq!(pool.available_slots(), CHUNK_POOL_SLOTS);

        // File cursor must remain untouched at 0 because all reads use pread64.
        let mut cursor_check = file.try_clone().expect("try_clone");
        assert_eq!(
            cursor_check.stream_position().expect("stream_position"),
            0
        );
    }

    #[test]
    fn is_unreadable_fd_error_maps_ebadf_and_eacces() {
        let ebadf = io::Error::from_raw_os_error(ERRNO_EBADF);
        let eacces = io::Error::from_raw_os_error(ERRNO_EACCES);
        let enoent = io::Error::from_raw_os_error(2);
        assert!(is_unreadable_fd_error(&ebadf));
        assert!(is_unreadable_fd_error(&eacces));
        assert!(!is_unreadable_fd_error(&enoent));
    }
}
