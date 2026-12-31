use std::assert_matches;
use std::cell::Cell;
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};

use super::{ReadError, read_limited};

type Step = Result<Frame<Bytes>, &'static str>;

struct Frames {
    steps: VecDeque<Step>,
    declared: Option<u64>,
    polls: usize,
    hints: Cell<usize>,
    pause_at: Option<usize>,
}

impl Frames {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            declared: None,
            polls: 0,
            hints: Cell::new(0),
            pause_at: None,
        }
    }

    fn data(chunks: &[&'static str]) -> Self {
        Self::new(
            chunks
                .iter()
                .map(|chunk| Ok(Frame::data(Bytes::from_static(chunk.as_bytes())))),
        )
    }
}

impl Body for Frames {
    type Data = Bytes;
    type Error = &'static str;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, &'static str>>> {
        if self.pause_at == Some(self.polls) {
            self.pause_at = None;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.polls += 1;
        Poll::Ready(self.steps.pop_front())
    }

    fn size_hint(&self) -> SizeHint {
        self.hints.update(|n| n + 1);
        self.declared
            .map_or_else(SizeHint::default, SizeHint::with_exact)
    }
}

fn outcome<E>(read: Result<Bytes, ReadError<E>>) -> Result<Bytes, String> {
    read.map_err(|error| error.to_string())
}

#[tokio::test]
async fn read_ahead_is_queried_only_when_a_second_chunk_needs_a_buffer() {
    for (chunks, hints) in [
        (&[][..], 1),
        (&["", "abc", ""], 1),
        (&["a", "", "b", "c", "d", "e"], 2),
    ] {
        let mut body = Frames::data(chunks);
        let bytes = read_limited(&mut body, 16).await.expect("read");
        assert_eq!(bytes, chunks.concat());
        assert_eq!(body.hints.get(), hints);
    }
}

#[tokio::test]
async fn bodies_up_to_the_limit_are_read_whole() {
    let read = [
        outcome(read_limited(Frames::data(&["ab", "cd"]), 4).await),
        outcome(read_limited(http_body_util::Empty::<Bytes>::new(), 0).await),
        outcome(read_limited(Frames::data(&["ab", "cd"]), 3).await),
        outcome(read_limited(Frames::data(&["x"]), 0).await),
    ];
    assert_eq!(
        read,
        [
            Ok(Bytes::from_static(b"abcd")),
            Ok(Bytes::new()),
            Err("httputil: body exceeds limit: max_bytes=3".to_owned()),
            Err("httputil: body exceeds limit: max_bytes=0".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_declared_length_over_the_limit_is_refused_before_reading() {
    let mut body = Frames::data(&["abcdef"]);
    body.declared = Some(6);
    let read = read_limited(&mut body, 5).await;
    assert_eq!(
        (outcome(read), body.polls),
        (
            Err("httputil: body exceeds limit: max_bytes=5".to_owned()),
            0
        )
    );
}

#[tokio::test]
async fn trailers_are_skipped_and_body_errors_are_kept() {
    let trailers = Frames::new([
        Ok(Frame::data(Bytes::from_static(b"ok"))),
        Ok(Frame::trailers(http::HeaderMap::new())),
    ]);
    let failing = Frames::new([Ok(Frame::data(Bytes::from_static(b"a"))), Err("reset")]);
    let read = (
        read_limited(trailers, 2).await.ok(),
        matches!(
            read_limited(failing, 8).await,
            Err(ReadError::Body("reset"))
        ),
    );
    assert_eq!(read, (Some(Bytes::from_static(b"ok")), true));
}

#[tokio::test]
async fn an_empty_frame_burst_yields_and_preserves_the_following_error() {
    let frames = (0..1024)
        .map(|_| Ok(Frame::data(Bytes::new())))
        .chain([Err("reset")]);
    let mut read = std::pin::pin!(read_limited(Frames::new(frames), 0));
    let mut yielded = false;
    let outcome = std::future::poll_fn(|cx| {
        let state = read.as_mut().poll(cx);
        yielded |= state.is_pending();
        state
    })
    .await;
    assert!(yielded);
    std::assert_matches!(outcome, Err(ReadError::Body("reset")));
}

#[tokio::test]
async fn a_forced_yield_keeps_the_payload_and_accumulated_limit() {
    let mut chunks = ["a"; 129];
    chunks[127] = "b";
    chunks[128] = "c";
    let mut read = std::pin::pin!(read_limited(Frames::data(&chunks), 129));
    assert!(
        read.as_mut()
            .poll(&mut Context::from_waker(std::task::Waker::noop()))
            .is_pending()
    );
    assert_eq!(read.await.expect("exact limit"), chunks.concat());
    std::assert_matches!(
        read_limited(Frames::data(&chunks), 128).await,
        Err(ReadError::TooLarge { limit: 128 })
    );
}

#[tokio::test]
async fn a_pending_read_resets_the_ready_frame_budget() {
    let mut body = Frames::data(&["a"; 128]);
    body.pause_at = Some(127);
    let mut read = std::pin::pin!(read_limited(body, 128));
    let mut suspensions = 0;
    let bytes = std::future::poll_fn(|cx| {
        let poll = read.as_mut().poll(cx);
        suspensions += usize::from(poll.is_pending());
        poll
    })
    .await
    .expect("complete body");
    assert_eq!(suspensions, 1);
    assert_eq!(bytes.as_ref(), &[b'a'; 128]);
}

#[tokio::test]
async fn a_single_chunk_is_returned_without_copying() {
    let chunk = Bytes::from(vec![7u8; 4096]);
    let body = Frames::new([
        Ok(Frame::data(Bytes::new())),
        Ok(Frame::data(chunk.clone())),
        Ok(Frame::trailers(http::HeaderMap::new())),
    ]);
    let read = read_limited(body, 4096).await.expect("read");
    assert_eq!((read.as_ptr(), read.len()), (chunk.as_ptr(), chunk.len()));
}

#[tokio::test]
async fn a_huge_declared_length_under_an_unbounded_limit_is_not_preallocated() {
    let mut body = Frames::data(&["abc", "def"]);
    body.declared = Some(u64::MAX / 2);
    let read = read_limited(body, u64::MAX).await.expect("read");
    assert_eq!(read, Bytes::from_static(b"abcdef"));
}

enum GiantBuf {
    Real(Bytes),
    Fake(usize),
}

impl bytes::Buf for GiantBuf {
    fn remaining(&self) -> usize {
        match self {
            Self::Real(b) => b.remaining(),
            Self::Fake(n) => *n,
        }
    }

    fn chunk(&self) -> &[u8] {
        match self {
            Self::Real(b) => b.chunk(),
            Self::Fake(_) => &[],
        }
    }

    fn advance(&mut self, cnt: usize) {
        match self {
            Self::Real(b) => b.advance(cnt),
            Self::Fake(n) => *n -= cnt,
        }
    }
}

struct GiantFrames {
    chunks: VecDeque<GiantBuf>,
}

impl Body for GiantFrames {
    type Data = GiantBuf;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Poll::Ready(self.chunks.pop_front().map(|buf| Ok(Frame::data(buf))))
    }
}

#[cfg(target_pointer_width = "64")]
#[tokio::test]
async fn total_byte_overflow_at_u64_max_is_rejected() {
    let body = GiantFrames {
        chunks: VecDeque::from([
            GiantBuf::Real(Bytes::from_static(b"a")),
            GiantBuf::Fake(usize::MAX),
        ]),
    };
    let outcome = read_limited(body, u64::MAX).await;
    assert_matches!(outcome, Err(ReadError::TooLarge { limit: u64::MAX }));
}

#[tokio::test]
async fn body_error_exposes_source() {
    #[derive(Debug, thiserror::Error)]
    #[error("boom")]
    struct Inner;

    struct FailBody;
    impl Body for FailBody {
        type Data = Bytes;
        type Error = Inner;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Inner>>> {
            Poll::Ready(Some(Err(Inner)))
        }
    }

    let err = read_limited(FailBody, 1024).await.unwrap_err();
    assert_eq!(err.to_string(), "httputil: read body");
    assert_eq!(
        std::error::Error::source(&err).map(ToString::to_string),
        Some("boom".to_owned())
    );
}
