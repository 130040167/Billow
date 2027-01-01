//! Bounded, non-waiting transfers shared by mixed and device TCP relays.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::AsyncWrite;

/// Advance the slice for every accepted byte, including on Pending or
/// error. The caller publishes progress once per burst of short writes.
pub(crate) fn write_available(
    cx: &mut Context<'_>,
    writer: &mut (impl AsyncWrite + Unpin),
    remaining: &mut &[u8],
    budget: usize,
) -> Poll<io::Result<()>> {
    for _ in 0..budget {
        if remaining.is_empty() {
            break;
        }
        let n = std::task::ready!(Pin::new(&mut *writer).poll_write(cx, remaining))?;
        if n == 0 {
            return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
        }
        *remaining = &remaining[n..];
    }
    Poll::Ready(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_budget_and_backpressure_leave_the_exact_suffix() {
        struct Short(usize);
        impl AsyncWrite for Short {
            fn poll_write(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
                data: &[u8],
            ) -> Poll<io::Result<usize>> {
                if self.0 == 5 {
                    return Poll::Pending;
                }
                assert_eq!(data[0] as usize, self.0);
                self.0 += 1;
                Poll::Ready(Ok(1))
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                unreachable!()
            }
            fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                unreachable!()
            }
        }
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut writer = Short(0);
        let mut rest = &[0, 1, 2, 3, 4, 5, 6][..];
        assert!(matches!(
            write_available(&mut cx, &mut writer, &mut rest, 4),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(rest, &[4, 5, 6]);
        assert!(write_available(&mut cx, &mut writer, &mut rest, 4).is_pending());
        assert_eq!(rest, &[5, 6]);
    }
}
