//! A "file" of ours that Windows' writers write to: what comes goes to a function.

use crate::locks::Mutex;
use std::sync::{MutexGuard, PoisonError};
use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Media::MediaFoundation::*;

/// Takes bytes for a place in the file.
type Take = Box<dyn FnMut(u64, &[u8]) + Send>;

#[implement(IMFByteStream)]
struct Stream(Mutex<State>);

struct State {
    at: u64,
    len: u64,
    take: Take,
}

/// (It can't refuse anything: who gets the bytes knows best what a fault means.)
pub fn to(take: impl FnMut(u64, &[u8]) + Send + 'static) -> IMFByteStream {
    Stream(Mutex::new(State { at: 0, len: 0, take: Box::new(take) })).into()
}

impl Stream_Impl {
    fn now(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl IMFByteStream_Impl for Stream_Impl {
    fn GetCapabilities(&self) -> Result<u32> {
        Ok(MFBYTESTREAM_IS_WRITABLE | MFBYTESTREAM_IS_SEEKABLE)
    }

    fn GetLength(&self) -> Result<u64> {
        Ok(self.now().len)
    }

    fn SetLength(&self, _length: u64) -> Result<()> {
        Ok(())
    }

    fn GetCurrentPosition(&self) -> Result<u64> {
        Ok(self.now().at)
    }

    fn SetCurrentPosition(&self, at: u64) -> Result<()> {
        self.now().at = at;
        Ok(())
    }

    fn IsEndOfStream(&self) -> Result<BOOL> {
        let now = self.now();
        Ok((now.at >= now.len).into())
    }

    fn Read(&self, _to: *mut u8, _len: u32, _read: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn BeginRead(&self, _to: *mut u8, _len: u32, _done: Ref<IMFAsyncCallback>, _state: Ref<IUnknown>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EndRead(&self, _result: Ref<IMFAsyncResult>) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }

    fn Write(&self, from: *const u8, len: u32) -> Result<u32> {
        if len == 0 {
            return Ok(0);
        }
        if from.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut now = self.now();
        let (at, end) = (now.at, now.at.checked_add(len.into()).ok_or(E_INVALIDARG)?);
        (now.take)(at, unsafe { std::slice::from_raw_parts(from, len as usize) });
        now.at = end;
        now.len = now.len.max(end);
        Ok(len)
    }

    /// It's written right away, and Windows is told so in its own way.
    fn BeginWrite(&self, from: *const u8, len: u32, done: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        let wrote = self.Write(from, len)?;
        unsafe {
            let mut count = None;
            MFCreateAttributes(&mut count, 1)?;
            let count: IMFAttributes = count.ok_or(E_INVALIDARG)?;
            count.SetUINT32(&WROTE, wrote)?;
            MFInvokeCallback(&MFCreateAsyncResult(&count, done.as_ref(), state.as_ref())?)
        }
    }

    fn EndWrite(&self, result: Ref<IMFAsyncResult>) -> Result<u32> {
        unsafe { result.ok()?.GetObject()?.cast::<IMFAttributes>()?.GetUINT32(&WROTE) }
    }

    fn Seek(&self, origin: MFBYTESTREAM_SEEK_ORIGIN, by: i64, _flags: u32) -> Result<u64> {
        let mut now = self.now();
        let from = if origin == msoCurrent { now.at } else { 0 };
        now.at = from.checked_add_signed(by).ok_or(E_INVALIDARG)?;
        Ok(now.at)
    }

    fn Flush(&self) -> Result<()> {
        Ok(())
    }

    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

/// How much a finished `BeginWrite` wrote.
const WROTE: GUID = GUID::from_u128(0x5b0f7c52_6f1e_4c0b_9a4e_2f5a0f1c7d31);
