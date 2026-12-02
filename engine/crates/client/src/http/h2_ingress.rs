// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! Inspect bounded HTTP/2 frames before Hyper's stream layer erases the
//! distinction between an oversized header list and other protocol errors.

use std::{
    io::{self, IoSlice},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
};

use bytes::{Buf, Bytes, BytesMut};
use futures_core::Stream;
use h2::{Codec, frame::Frame, proto};
use hyper::rt::{Read, ReadBuf, ReadBufCursor, Write};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::response::HEAD_LIMIT;

pub(super) const HEADER_LIST_MAX: u32 = HEAD_LIMIT as u32 + 1;

const HEADERS: u8 = 1;
const CONTINUATION: u8 = 9;
const PREFACE_LEN: usize = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".len();

#[derive(Default)]
pub(super) struct HeadState(AtomicBool);

impl HeadState {
    pub(super) fn begin(&self) {
        self.0.store(false, Ordering::Release);
    }

    pub(super) fn overflowed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub(super) struct HeadGuard<I> {
    io: I,
    decoder: Option<Codec<DecoderInput, Bytes>>,
    head: Arc<HeadState>,
    preface: usize,
    outbound: FrameCursor,
    inbound: FrameCursor,
    // Physical::send serializes requests. The outbound HEADERS supplies the
    // stream ID, which Hyper's response future does not expose.
    pending_stream: Option<u32>,
    header_stream: Option<u32>,
}

impl<I> HeadGuard<I> {
    pub(super) fn new(io: I) -> (Self, Arc<HeadState>) {
        let mut decoder = Codec::new(DecoderInput::default());
        decoder.set_max_recv_header_list_size(HEADER_LIST_MAX as usize);
        let head = Arc::new(HeadState::default());
        (
            Self {
                io,
                decoder: Some(decoder),
                head: head.clone(),
                preface: PREFACE_LEN,
                outbound: FrameCursor::default(),
                inbound: FrameCursor::default(),
                pending_stream: None,
                header_stream: None,
            },
            head,
        )
    }

    fn sent(&mut self, bytes: &[u8]) {
        let preface = self.preface.min(bytes.len());
        self.preface -= preface;
        let mut bytes = &bytes[preface..];
        while !bytes.is_empty() {
            if let (_, Some((HEADERS, stream))) = self.outbound.take(&mut bytes) {
                self.pending_stream = Some(stream);
            }
        }
    }

    fn observe(&mut self, cx: &mut Context<'_>, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() && self.decoder.is_some() {
            // Feed one frame at a time so an abuse-limit error can be tied to
            // its header block even though the codec omits the stream ID.
            let (part, frame) = self.inbound.take(&mut bytes);
            if let Some((kind, stream)) = frame {
                match kind {
                    HEADERS => self.header_stream = Some(stream),
                    CONTINUATION if self.header_stream == Some(stream) => {}
                    _ => self.header_stream = None,
                }
            }
            self.observe_frame(cx, part)?;
        }
        Ok(())
    }

    fn observe_frame(&mut self, cx: &mut Context<'_>, bytes: &[u8]) -> io::Result<()> {
        let active = self.pending_stream.is_some() && self.pending_stream == self.header_stream;
        let Some(decoder) = &mut self.decoder else {
            return Ok(());
        };
        decoder.get_mut().0.extend_from_slice(bytes);
        loop {
            match Pin::new(&mut *decoder).poll_next(cx) {
                Poll::Ready(Some(Ok(Frame::Headers(headers)))) if active => {
                    let oversized = headers.is_over_size();
                    if let Some(status) = headers.into_parts().0.status {
                        if oversized {
                            return Err(self.oversize());
                        }
                        if !status.is_informational() {
                            self.pending_stream = None;
                        }
                    }
                }
                // The pinned codec uses this locally generated connection
                // error for decoded lists that exceed its abuse limit. A
                // peer's GOAWAY arrives as a frame, rather than this error.
                Poll::Ready(Some(Err(proto::Error::GoAway(
                    data,
                    reason,
                    proto::Initiator::Library,
                )))) if reason == h2::Reason::ENHANCE_YOUR_CALM
                    && data.as_ref() == b"header_list_way_too_large"
                    && active =>
                {
                    return Err(self.oversize());
                }
                Poll::Ready(Some(Err(proto::Error::Reset(..)) | Ok(_))) => {}
                Poll::Ready(Some(Err(_)) | None) => {
                    // Hyper processes the same bytes and owns connection
                    // errors other than the two confirmed overflows above.
                    self.decoder = None;
                    return Ok(());
                }
                Poll::Pending => return Ok(()),
            }
        }
    }

    fn oversize(&self) -> io::Error {
        self.head.0.store(true, Ordering::Release);
        io::Error::new(io::ErrorKind::InvalidData, "HTTP/2 header list too large")
    }
}

impl<I: Read + Unpin> Read for HeadGuard<I> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut target: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.decoder.is_none() {
            return Pin::new(&mut this.io).poll_read(cx, target);
        }
        let mut scratch = [0; 8192];
        let capacity = target.remaining().min(scratch.len());
        let mut received = ReadBuf::new(&mut scratch[..capacity]);
        ready!(Pin::new(&mut this.io).poll_read(cx, received.unfilled()))?;
        let bytes = received.filled();
        this.observe(cx, bytes)?;
        target.put_slice(bytes);
        Poll::Ready(Ok(()))
    }
}

impl<I: Write + Unpin> Write for HeadGuard<I> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let n = ready!(Pin::new(&mut this.io).poll_write(cx, buf))?;
        this.sent(&buf[..n]);
        Poll::Ready(Ok(n))
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let n = ready!(Pin::new(&mut this.io).poll_write_vectored(cx, bufs))?;
        let mut remaining = n;
        for buf in bufs {
            let written = remaining.min(buf.len());
            this.sent(&buf[..written]);
            remaining -= written;
            if remaining == 0 {
                break;
            }
        }
        Poll::Ready(Ok(n))
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
    }
}

/// Split arbitrary I/O chunks at frame boundaries without buffering payloads.
#[derive(Default)]
struct FrameCursor {
    header: [u8; 9],
    used: usize,
    remaining: usize,
}

impl FrameCursor {
    fn take<'a>(&mut self, input: &mut &'a [u8]) -> (&'a [u8], Option<(u8, u32)>) {
        let mut consumed = 0;
        let mut frame = None;
        if self.remaining == 0 {
            consumed = (self.header.len() - self.used).min(input.len());
            let end = self.used + consumed;
            self.header[self.used..end].copy_from_slice(&input[..consumed]);
            self.used = end;
            if self.used == self.header.len() {
                let [a, b, c, kind, _, s1, s2, s3, s4] = self.header;
                self.remaining = u32::from_be_bytes([0, a, b, c]) as usize;
                let stream = u32::from_be_bytes([s1 & 0x7f, s2, s3, s4]);
                frame = Some((kind, stream));
                self.used = 0;
            }
        }
        let payload = self.remaining.min(input.len() - consumed);
        self.remaining -= payload;
        let (part, rest) = input.split_at(consumed + payload);
        *input = rest;
        (part, frame)
    }
}

#[derive(Default)]
struct DecoderInput(BytesMut);

impl AsyncRead for DecoderInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        target: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.0.is_empty() {
            // Polled synchronously again when the real socket supplies bytes.
            return Poll::Pending;
        }
        let n = self.0.len().min(target.remaining());
        target.put_slice(&self.0[..n]);
        self.0.advance(n);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for DecoderInput {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(Err(io::ErrorKind::Unsupported.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
