// Enabled only on docs.rs (see `[package.metadata.docs.rs]`), where rustdoc
// runs on nightly; `doc_cfg` is what renders the "Available on crate feature"
// badges on feature-gated items.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]
#![deny(unsafe_code, missing_docs)]
#![cfg_attr(not(test), no_std)]

use bitflags::bitflags;
use core::fmt;

/// Provides blocking implementation
pub mod blocking;

/// Provides asynchronous implementation with feature `embedded-hal-async`
#[cfg(feature = "embedded-hal-async")]
#[cfg_attr(docsrs, doc(cfg(feature = "embedded-hal-async")))]
pub mod asynchronous;

mod command;

use embedded_hal::i2c::SevenBitAddress;
#[cfg(feature = "measurements")]
use measurements::{Humidity, Temperature};

/// Errors returned by the driver.
pub use sensirion_core::Error;

/// The sensor's I2C address. Unlike most of the Sensirion range the SGP4x has
/// no address pin, so this is the only address the sensor answers on; use
/// [`new_with_address`](blocking::Sgp4x::new_with_address) for a bus that
/// translates it.
pub const I2C_ADDRESS: SevenBitAddress = 0x59;

/// How long to wait before reading a measurement result a second time when
/// the sensor NACKed the first read.
///
/// The driver waits each command's datasheet maximum before reading, but
/// the sensor NACKs its address while a measurement is still running and
/// the datasheet allows polling until it ACKs. ESPHome waits 55 ms rather
/// than 50 for an SGP41 measurement, so a slow part is plausible; one retry
/// after this long covers that without lengthening every measurement.
pub(crate) const MEASUREMENT_RETRY_WAIT_US: u32 = 5_000;

/// Whether a bus error is the sensor NACKing, i.e. still busy.
pub(crate) fn is_nack<E: embedded_hal::i2c::Error>(error: &E) -> bool {
    matches!(error.kind(), embedded_hal::i2c::ErrorKind::NoAcknowledge(_))
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Sgp40 {}
    impl Sealed for super::Sgp41 {}
}

/// Which sensor of the SGP4x family the driver talks to, tracked in the type
/// system.
///
/// Implemented only by [`Sgp40`] and [`Sgp41`]. The variant decides the
/// command codes, the measurement duration and how many words a measurement
/// returns, so the two sensors cannot be mixed up at runtime.
pub trait DeviceVariant: sealed::Sealed + Copy + fmt::Debug {
    /// The runtime tag for this variant.
    const VARIANT: Variant;
}

/// Runtime counterpart of [`DeviceVariant`], for the places where the driver
/// has to branch on which sensor it is talking to.
///
/// Marked `#[non_exhaustive]` so another sensor of the family can be added
/// without a breaking change: [`DeviceVariant`] is sealed, so gaining a marker
/// type is additive, but matching this enum exhaustively would not be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Variant {
    /// The SGP40.
    Sgp40,

    /// The SGP41.
    Sgp41,
}

/// The SGP40: one humidity-compensated VOC raw signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sgp40;

impl DeviceVariant for Sgp40 {
    const VARIANT: Variant = Variant::Sgp40;
}

/// The SGP41: humidity-compensated VOC *and* NOx raw signals, plus the
/// conditioning command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sgp41;

impl DeviceVariant for Sgp41 {
    const VARIANT: Variant = Variant::Sgp41;
}

/// The humidity and temperature the sensor compensates its raw signals
/// against.
///
/// Both measurement commands carry a compensation pair; the sensor has no way
/// to measure ambient humidity itself. Pass [`Compensation::DEFAULT`] (what
/// [`measure_raw_signals`](blocking::Sgp4x::measure_raw_signals) uses) when
/// no humidity reading is available, or build one from a nearby RH/T sensor
/// such as an SHT3x for a compensated signal.
///
/// Values are stored as the sensor's own ticks, so the integer constructors
/// need no floating-point support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compensation {
    humidity: u16,
    temperature: u16,
}

impl Compensation {
    /// The datasheet's default compensation: 50 %RH and 25 °C.
    pub const DEFAULT: Self = Compensation {
        humidity: 0x8000,
        temperature: 0x6666,
    };

    /// Builds a compensation pair from a temperature and a relative
    /// humidity. Values outside the sensor's range (−45…130 °C, 0…100 %RH)
    /// are clamped.
    #[cfg(feature = "measurements")]
    #[cfg_attr(docsrs, doc(cfg(feature = "measurements")))]
    pub fn new(temperature: Temperature, humidity: Humidity) -> Self {
        Compensation {
            humidity: humidity_to_raw(humidity.as_percent()),
            temperature: temperature_to_raw(temperature.as_celsius()),
        }
    }

    /// Builds a compensation pair from a temperature in m°C and a relative
    /// humidity in m%RH, without floating point. Out-of-range values are
    /// clamped.
    pub fn from_milli(temperature_milli_celsius: i32, humidity_milli_percent: u32) -> Self {
        let temperature = rounded_ticks(i64::from(temperature_milli_celsius) + 45_000, 175_000);
        let humidity = rounded_ticks(i64::from(humidity_milli_percent), 100_000);
        Compensation {
            humidity: humidity.clamp(0, 65_535) as u16,
            temperature: temperature.clamp(0, 65_535) as u16,
        }
    }

    /// Wraps the raw tick values as the sensor stores them.
    pub const fn from_ticks(temperature: u16, humidity: u16) -> Self {
        Compensation {
            humidity,
            temperature,
        }
    }

    /// The raw temperature ticks.
    pub const fn temperature_ticks(self) -> u16 {
        self.temperature
    }

    /// The raw humidity ticks.
    pub const fn humidity_ticks(self) -> u16 {
        self.humidity
    }

    /// The command arguments, in the order the datasheet specifies: relative
    /// humidity first, then temperature.
    pub(crate) fn args(self) -> [u16; 2] {
        [self.humidity, self.temperature]
    }
}

impl Default for Compensation {
    fn default() -> Self {
        Compensation::DEFAULT
    }
}

/// The sensor's raw signal(s), before the Gas Index Algorithm turns them into
/// a VOC or NOx index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawMeasurement {
    /// A VOC-only reading: every SGP40 measurement, and the SGP41's
    /// conditioning command.
    Partial {
        /// Volatile organic compounds (VOC) raw signal, in ticks.
        voc: u16,
    },

    /// A VOC and NOx reading, from an SGP41 measurement.
    Full {
        /// Volatile organic compounds (VOC) raw signal, in ticks.
        voc: u16,

        /// Nitrogen oxides (NOx) raw signal, in ticks.
        nox: u16,
    },
}

impl RawMeasurement {
    /// The VOC raw signal, which both kinds of reading carry.
    pub fn voc(&self) -> u16 {
        match *self {
            RawMeasurement::Partial { voc } => voc,
            RawMeasurement::Full { voc, .. } => voc,
        }
    }

    /// The NOx raw signal, or `None` for a VOC-only reading.
    pub fn nox(&self) -> Option<u16> {
        match *self {
            RawMeasurement::Partial { .. } => None,
            RawMeasurement::Full { nox, .. } => Some(nox),
        }
    }

    /// Parses a VOC-only reading from the 3-byte bus response (word + CRC).
    ///
    /// The CRC is expected to have been validated already.
    pub(crate) fn from_voc_word(buffer: &[u8; 3]) -> Self {
        RawMeasurement::Partial {
            voc: u16::from_be_bytes([buffer[0], buffer[1]]),
        }
    }

    /// Parses a VOC and NOx reading from the 6-byte bus response
    /// (VOC word, CRC, NOx word, CRC).
    ///
    /// The CRCs are expected to have been validated already.
    pub(crate) fn from_voc_nox_words(buffer: &[u8; 6]) -> Self {
        RawMeasurement::Full {
            voc: u16::from_be_bytes([buffer[0], buffer[1]]),
            nox: u16::from_be_bytes([buffer[3], buffer[4]]),
        }
    }
}

#[cfg(test)]
impl From<RawMeasurement> for Vec<u8> {
    fn from(value: RawMeasurement) -> Self {
        let mut bytes = word_with_crc(value.voc());
        if let Some(nox) = value.nox() {
            bytes.extend(word_with_crc(nox));
        }
        bytes
    }
}

/// The high byte an SGP40 reports when every test passed.
const SELF_TEST_PASSED: u8 = 0xd4;

/// The SGP41 self-test bits that carry a verdict: bit 0 for the VOC pixel,
/// bit 1 for the NOx pixel.
const SGP41_PIXEL_BITS: u8 = 0b0011;

/// The SGP41 self-test bits whose meaning Sensirion documents
/// inconsistently: the datasheet says to ignore bits 2 and 3, while the
/// header of Sensirion's reference C driver describes all four low bits as
/// per-pixel results.
const SGP41_UNDEFINED_BITS: u8 = 0b1100;

bitflags! {
    /// Result of the built-in self test, which checks the integrity of both
    /// the hotplate and the MOx material.
    ///
    /// [`TestResult::passed`] looks only at the two pixel flags. Only
    /// the SGP41 reports which pixel failed — an SGP40 answers pass or fail
    /// for the sensor as a whole, so its failures surface as
    /// [`TestResult::VOC_FAILURE`], the one pixel it has.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TestResult: u16 {
        /// One or more tests of the VOC pixel failed.
        const VOC_FAILURE = 1 << 0;

        /// One or more tests of the NOx pixel failed (SGP41 only).
        const NOX_FAILURE = 1 << 1;
    }
}

impl TestResult {
    /// Whether every test passed: neither pixel reported a failure.
    ///
    /// Bits outside the two pixel flags do not count against the sensor;
    /// see [`TestResult::undefined_bits`].
    pub fn passed(&self) -> bool {
        !self.intersects(TestResult::VOC_FAILURE | TestResult::NOX_FAILURE)
    }

    /// Any of the SGP41's undefined self-test bits (bits 2 and 3) the sensor
    /// set, or 0.
    ///
    /// The datasheet says to ignore them and [`passed`](Self::passed) does,
    /// but Sensirion's reference C driver documents all four low bits as
    /// per-pixel results, so they are kept here rather than discarded. A
    /// nonzero value is worth logging; it is not a failure by the
    /// datasheet's definition.
    pub fn undefined_bits(&self) -> u16 {
        self.bits() & u16::from(SGP41_UNDEFINED_BITS)
    }

    /// Checks if one or more tests of the VOC pixel failed.
    pub fn voc_failure(&self) -> bool {
        self.intersects(TestResult::VOC_FAILURE)
    }

    /// Checks if one or more tests of the NOx pixel failed.
    pub fn nox_failure(&self) -> bool {
        self.intersects(TestResult::NOX_FAILURE)
    }

    /// Parses the self-test result from the 3-byte bus response
    /// (word + CRC).
    ///
    /// The two sensors answer differently, so the variant decides how to
    /// read the word. The CRC is expected to have been validated already.
    pub(crate) fn from_words(variant: Variant, buffer: &[u8; 3]) -> Self {
        match variant {
            // The SGP40 answers `0xd400` when it passes and `0x4b00` when it
            // does not, without saying which test failed. It has only the VOC
            // pixel, so that is what a failure is reported against.
            Variant::Sgp40 => {
                if buffer[0] == SELF_TEST_PASSED {
                    TestResult::empty()
                } else {
                    TestResult::VOC_FAILURE
                }
            }
            // The SGP41 puts one flag per pixel in bits 0 and 1 of the low
            // byte, and the datasheet says to ignore the high byte entirely.
            // Bits 2 and 3 are retained for `undefined_bits` but are not
            // flags, so `passed` ignores them as the datasheet asks.
            Variant::Sgp41 => TestResult::from_bits_retain(u16::from(
                buffer[1] & (SGP41_PIXEL_BITS | SGP41_UNDEFINED_BITS),
            )),
        }
    }
}

impl fmt::Display for TestResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        bitflags::parser::to_writer(self, f)
    }
}

/// The SGP41's self-test response for a given set of failures (test helper).
/// The high byte is one the datasheet says to ignore; 0xd4 is used because
/// that is what the SGP40 sends on a pass.
#[cfg(test)]
impl From<TestResult> for Vec<u8> {
    fn from(value: TestResult) -> Self {
        word_with_crc(u16::from(SELF_TEST_PASSED) << 8 | (value.bits() & 0x000f))
    }
}

/// The SGP40's self-test response, which is pass or fail and nothing more
/// (test helper).
#[cfg(test)]
pub(crate) fn sgp40_self_test_response(passed: bool) -> Vec<u8> {
    word_with_crc(if passed { 0xd400 } else { 0x4b00 })
}

/// Scales `value / full_scale` onto the sensor's 0..=65535 ticks, rounding
/// to the nearest tick (halves up) so the datasheet's reference values come
/// out exactly: 50 %RH is 32767.5 ticks, which the datasheet gives as 0x8000.
fn rounded_ticks(value: i64, full_scale: i64) -> i64 {
    // Rounding before clamping is safe: anything below zero clamps to 0, and
    // `div_euclid` keeps small negative values from rounding toward zero.
    (value * 65_535 + full_scale / 2).div_euclid(full_scale)
}

/// Rounds a tick value to the nearest whole tick and clamps it to range.
///
/// `f64::round` is not available in `core`, so this adds a half and lets the
/// saturating `as` cast truncate the (non-negative, clamped) result.
#[cfg(feature = "measurements")]
fn round_ticks(raw: f64) -> u16 {
    (raw.clamp(0.0, u16::MAX as f64) + 0.5) as u16
}

/// Converts °C to the sensor's raw temperature ticks, clamping to range.
#[cfg(feature = "measurements")]
fn temperature_to_raw(celsius: f64) -> u16 {
    round_ticks((celsius + 45.0) * u16::MAX as f64 / 175.0)
}

/// Converts %RH to the sensor's raw humidity ticks, clamping to range.
#[cfg(feature = "measurements")]
fn humidity_to_raw(percent: f64) -> u16 {
    round_ticks(percent * u16::MAX as f64 / 100.0)
}

/// A word followed by its CRC, as sent on the bus (test helper).
#[cfg(test)]
pub(crate) fn word_with_crc(word: u16) -> Vec<u8> {
    let bytes = word.to_be_bytes();
    vec![bytes[0], bytes[1], sensirion_i2c::crc8::calculate(&bytes)]
}

#[cfg(test)]
mod tests {
    use ctor::ctor;
    use env_logger::{Builder, Env};

    use crate::{Compensation, RawMeasurement, TestResult, Variant};

    #[ctor]
    fn init_logger() {
        let _ = Builder::from_env(Env::default()).try_init();
    }

    #[test]
    fn test_compensation_defaults_match_datasheet() {
        // The datasheet's default parameters: 50 %RH and 25 °C.
        assert_eq!(Compensation::DEFAULT.humidity_ticks(), 0x8000);
        assert_eq!(Compensation::DEFAULT.temperature_ticks(), 0x6666);
        assert_eq!(Compensation::default(), Compensation::DEFAULT);
        // Relative humidity is sent first.
        assert_eq!(Compensation::DEFAULT.args(), [0x8000, 0x6666]);
    }

    /// Tests for the constructors that need the `measurements` feature.
    #[cfg(feature = "measurements")]
    mod measurements {
        use super::*;
        use ::measurements::{Humidity, Temperature};

        #[test]
        fn test_compensation_from_measurements() {
            let compensation = Compensation::new(
                Temperature::from_celsius(25.0),
                Humidity::from_percent(50.0),
            );
            assert_eq!(compensation.temperature_ticks(), 0x6666);
            // 50 %RH is 32767.5 ticks, which rounds to the datasheet's 0x8000.
            assert_eq!(compensation.humidity_ticks(), 0x8000);
            assert_eq!(compensation, Compensation::DEFAULT);
        }

        #[test]
        fn test_compensation_float_and_integer_constructors_agree() {
            for (celsius, percent) in [(-45.0, 0.0), (0.0, 12.5), (25.0, 50.0), (130.0, 100.0)] {
                let float = Compensation::new(
                    Temperature::from_celsius(celsius),
                    Humidity::from_percent(percent),
                );
                let integer =
                    Compensation::from_milli((celsius * 1000.0) as i32, (percent * 1000.0) as u32);
                let t_err = float
                    .temperature_ticks()
                    .abs_diff(integer.temperature_ticks());
                let h_err = float.humidity_ticks().abs_diff(integer.humidity_ticks());
                assert!(t_err <= 1, "{celsius} °C: off by {t_err} ticks");
                assert!(h_err <= 1, "{percent} %RH: off by {h_err} ticks");
            }
        }

        #[test]
        fn test_compensation_clamps_floats() {
            let low = Compensation::new(
                Temperature::from_celsius(-100.0),
                Humidity::from_percent(-10.0),
            );
            assert_eq!(low.args(), [0, 0]);

            let high = Compensation::new(
                Temperature::from_celsius(200.0),
                Humidity::from_percent(150.0),
            );
            assert_eq!(high.args(), [u16::MAX, u16::MAX]);
        }
    }

    #[test]
    fn test_compensation_from_milli_matches_datasheet_references() {
        // The datasheet's reference values: 50 %RH / 25 °C are the defaults,
        // and its range limits map to the ends of the tick range.
        assert_eq!(
            Compensation::from_milli(25_000, 50_000),
            Compensation::DEFAULT
        );
        assert_eq!(
            Compensation::from_milli(-45_000, 0).args(),
            [0x0000, 0x0000]
        );
        assert_eq!(
            Compensation::from_milli(130_000, 100_000).args(),
            [0xffff, 0xffff]
        );
        // Just below the lower limit still clamps to zero rather than
        // rounding toward it from the wrong side.
        assert_eq!(Compensation::from_milli(-45_001, 0).temperature_ticks(), 0);
    }

    #[test]
    fn test_compensation_clamps() {
        assert_eq!(Compensation::from_milli(-100_000, 0).args(), [0, 0]);
        assert_eq!(
            Compensation::from_milli(200_000, 150_000).args(),
            [u16::MAX, u16::MAX]
        );
    }

    #[test]
    fn test_compensation_ticks_round_trip() {
        let compensation = Compensation::from_ticks(0x1234, 0x5678);
        assert_eq!(compensation.temperature_ticks(), 0x1234);
        assert_eq!(compensation.humidity_ticks(), 0x5678);
        assert_eq!(compensation.args(), [0x5678, 0x1234]);
    }

    #[test]
    fn test_raw_measurement_from_words() {
        // CRC bytes are ignored by the parser.
        let partial = RawMeasurement::from_voc_word(&[0x66, 0x66, 0x93]);
        assert_eq!(partial, RawMeasurement::Partial { voc: 0x6666 });
        assert_eq!(partial.voc(), 0x6666);
        assert_eq!(partial.nox(), None);

        let full = RawMeasurement::from_voc_nox_words(&[0x66, 0x66, 0x93, 0x80, 0x00, 0xa2]);
        assert_eq!(
            full,
            RawMeasurement::Full {
                voc: 0x6666,
                nox: 0x8000
            }
        );
        assert_eq!(full.voc(), 0x6666);
        assert_eq!(full.nox(), Some(0x8000));
    }

    #[test]
    fn test_test_result_from_words_sgp41() {
        // The high byte is to be ignored and must not become a flag.
        let passed = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x00, 0x5a]);
        assert!(passed.passed());
        assert!(!passed.voc_failure());
        assert!(!passed.nox_failure());

        let voc_failed = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x01, 0x00]);
        assert!(!voc_failed.passed());
        assert!(voc_failed.voc_failure());
        assert!(!voc_failed.nox_failure());

        let nox_failed = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x02, 0x00]);
        assert!(!nox_failed.voc_failure());
        assert!(nox_failed.nox_failure());

        let both_failed = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x03, 0x00]);
        assert_eq!(
            both_failed,
            TestResult::VOC_FAILURE | TestResult::NOX_FAILURE
        );
        assert_eq!(both_failed.to_string(), "VOC_FAILURE | NOX_FAILURE");

        // Any high byte is ignored, not just 0xd4.
        assert!(TestResult::from_words(Variant::Sgp41, &[0x00, 0x00, 0x00]).passed());
        assert!(TestResult::from_words(Variant::Sgp41, &[0xff, 0x00, 0x00]).passed());

        // Bits 2 and 3 are kept for inspection but, per the datasheet, do not
        // fail the test.
        let undefined = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x0c, 0x00]);
        assert!(undefined.passed());
        assert_eq!(undefined.undefined_bits(), 0x0c);
        assert!(!undefined.voc_failure());
        assert!(!undefined.nox_failure());

        // They do not mask a real pixel failure either.
        let failed_with_undefined = TestResult::from_words(Variant::Sgp41, &[0xd4, 0x05, 0x00]);
        assert!(!failed_with_undefined.passed());
        assert!(failed_with_undefined.voc_failure());
        assert_eq!(failed_with_undefined.undefined_bits(), 0x04);

        // Bits above the low nibble are not part of the result at all.
        assert_eq!(
            TestResult::from_words(Variant::Sgp41, &[0xd4, 0xf0, 0x00]).bits(),
            0
        );
    }

    #[test]
    fn test_test_result_from_words_sgp40() {
        // The SGP40 answers 0xd400 or 0x4b00; the verdict is in the high byte.
        let passed = TestResult::from_words(Variant::Sgp40, &[0xd4, 0x00, 0x5a]);
        assert!(passed.passed());

        let failed = TestResult::from_words(Variant::Sgp40, &[0x4b, 0x00, 0x00]);
        assert!(!failed.passed());
        assert!(failed.voc_failure());
        assert!(!failed.nox_failure());
    }
}
