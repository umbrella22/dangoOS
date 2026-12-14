//! One conversion, including the status from the same magnetometer. The retry
//! budget is per poll, not per register. Never replay a partially read burst.
use core::ops::AsyncFnMut;

const DATA: u8 = 0x42;
const STATUS: u8 = 0x4a;
pub(crate) const DRDY: u8 = 1;
pub(crate) const OVERFLOW_XY: i16 = -4096;
pub(crate) const OVERFLOW_Z: i16 = -16384;

#[derive(Debug, PartialEq)]
pub(crate) struct Raw {
    pub xyz: [i16; 3],
    pub rhall: u16,
    pub status: u8,
}

/// `fault` preserves the first failed register and transport error even if
/// the retry succeeds. A status failure must not re-read (and clear) DRDY.
pub(crate) async fn sample<E>(
    mut read: impl AsyncFnMut(u8, &mut [u8]) -> Result<(), E>,
    fault: &mut Option<(u8, E)>,
) -> Result<Option<Raw>, ()> {
    let mut data = [0; 8];
    if let Err(e) = read(DATA, &mut data).await {
        *fault = Some((DATA, e));
        read(DATA, &mut data).await.map_err(|_| ())?;
    }
    let x = ((data[1] as i8 as i16) * 32) | ((data[0] >> 3) as i16);
    let y = ((data[3] as i8 as i16) * 32) | ((data[2] >> 3) as i16);
    let z = ((data[5] as i8 as i16) * 128) | ((data[4] >> 1) as i16);
    if data[6] & DRDY == 0 || x == OVERFLOW_XY || y == OVERFLOW_XY || z == OVERFLOW_Z {
        // A failed burst may already have consumed DRDY. No new sample is
        // not recovery: the caller must invalidate rather than retain stale XYZ.
        return if fault.is_some() { Err(()) } else { Ok(None) };
    }
    let mut status = [0];
    if let Err(e) = read(STATUS, &mut status).await {
        if fault.is_some() {
            return Err(());
        }
        *fault = Some((STATUS, e));
        read(STATUS, &mut status).await.map_err(|_| ())?;
    }
    Ok(Some(Raw {
        xyz: [x, y, z],
        rhall: ((data[7] as u16) << 6) | ((data[6] >> 2) as u16),
        status: status[0],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    const GOOD: &[u8] = &[8, 0, 248, 255, 4, 0, 5, 2];
    const STATUS_OK: &[u8] = &[0x81];
    const IDLE: &[u8] = &[0; 8];
    const OVERFLOW: &[u8] = &[0, 128, 0, 0, 0, 0, 1, 0];

    fn run(steps: &[(u8, &[u8])], failed_reg: Option<u8>) -> Result<Option<Raw>, ()> {
        let mut steps = steps.iter();
        let mut fault = None;
        let result = {
            let mut op = pin!(sample(
                async |reg, dest: &mut [u8]| {
                    let &(expected, bytes) = steps.next().expect("exceeded transfer budget");
                    assert_eq!(reg, expected);
                    if bytes.is_empty() {
                        dest.fill(0xff); // a failed transfer can clobber the buffer
                        return Err("bus");
                    }
                    dest.copy_from_slice(bytes);
                    Ok(())
                },
                &mut fault
            ));
            let Poll::Ready(result) = op.as_mut().poll(&mut Context::from_waker(Waker::noop()))
            else {
                panic!()
            };
            result
        };
        assert_eq!(steps.len(), 0);
        assert_eq!(fault, failed_reg.map(|reg| (reg, "bus")));
        result
    }

    #[test]
    fn retries_only_the_failed_register() {
        let good = run(&[(DATA, GOOD), (STATUS, STATUS_OK)], None);
        assert_eq!(
            good,
            Ok(Some(Raw {
                xyz: [1, -1, 2],
                rhall: 129,
                status: 0x81
            }))
        );
        assert_eq!(
            run(
                &[(DATA, &[]), (DATA, GOOD), (STATUS, STATUS_OK)],
                Some(DATA)
            ),
            good
        );
        assert_eq!(
            run(
                &[(DATA, GOOD), (STATUS, &[]), (STATUS, STATUS_OK)],
                Some(STATUS)
            ),
            good
        );
    }

    #[test]
    fn no_fresh_conversion_cannot_recover_a_transport_error() {
        for stale in [IDLE, OVERFLOW] {
            assert_eq!(run(&[(DATA, stale)], None), Ok(None));
            assert_eq!(run(&[(DATA, &[]), (DATA, stale)], Some(DATA)), Err(()));
        }
    }

    #[test]
    fn second_failure_invalidates_without_a_third_attempt() {
        assert_eq!(run(&[(DATA, &[]), (DATA, &[])], Some(DATA)), Err(()));
        assert_eq!(
            run(&[(DATA, &[]), (DATA, GOOD), (STATUS, &[])], Some(DATA)),
            Err(())
        );
        assert_eq!(
            run(&[(DATA, GOOD), (STATUS, &[]), (STATUS, &[])], Some(STATUS)),
            Err(())
        );
    }
}
