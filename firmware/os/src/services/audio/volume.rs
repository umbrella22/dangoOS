//! Map logical volume (settings, apps and AVRCP) to the speaker's DAC gain.
// ES8311 register 0x32 has 0.5 dB steps, with 0 dB at 191.
const ZERO_DB_REGISTER: i16 = 191;

/// Full-volume gain in whole dB. The DAC's positive gain is outside the
/// speaker control's range. Existing boards start with the original -15 dB cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputCeiling(i16);

impl OutputCeiling {
    pub const MIN_DB: i16 = -60;
    pub const MAX_DB: i16 = 0;
    pub const DEFAULT: Self = Self(-15);

    pub fn from_db(db: i64) -> Option<Self> {
        (i64::from(Self::MIN_DB)..=i64::from(Self::MAX_DB))
            .contains(&db)
            .then_some(Self(db as i16))
    }

    pub const fn db(self) -> i16 {
        self.0
    }

    pub fn dac_register(self, percent: u8) -> Result<u8, &'static str> {
        if percent > 100 {
            return Err("audio volume range");
        }
        let floor = ZERO_DB_REGISTER + 2 * Self::MIN_DB;
        let span = 2 * (self.0 - Self::MIN_DB);
        Ok((floor + i16::from(percent) * span / 100) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_curve_and_adjustable_full_volume_gain() {
        for percent in 0..=100u8 {
            assert_eq!(
                OutputCeiling::DEFAULT.dac_register(percent),
                Ok(71 + (u16::from(percent) * 90 / 100) as u8)
            );
        }
        for db in OutputCeiling::MIN_DB..=OutputCeiling::MAX_DB {
            let ceiling = OutputCeiling::from_db(i64::from(db)).unwrap();
            let full = (191 + 2 * db) as u8;
            let mut previous = ceiling.dac_register(0).unwrap();
            assert_eq!(previous, 71);
            for percent in 1..=100 {
                let register = ceiling.dac_register(percent).unwrap();
                assert!((previous..=full).contains(&register));
                previous = register;
            }
            assert_eq!(previous, full);
            assert!(ceiling.dac_register(101).is_err());
        }
    }
}
