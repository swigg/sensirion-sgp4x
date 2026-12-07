//! Asynchronous driver, available with the `embedded-hal-async` feature.
//!
//! The mirror of [`crate::blocking`]: the same methods, awaited. This example
//! drives it with `futures`' executor so it runs on a host; on a target it
//! would be an embassy task or whatever your runtime provides.
//!
//! ```rust,no_run
//! use embedded_hal_mock::eh1::{delay::NoopDelay, i2c};
//! use sensirion_sgp4x::{asynchronous::Sgp41Driver, Compensation};
//!
//! futures::executor::block_on(async {
//!     // Replace these two with your platform's async I2C bus and delay
//!     // provider; nothing below changes.
//!     let mut sensor = Sgp41Driver::new(i2c::Mock::new(&[]), NoopDelay::new());
//!
//!     let test = sensor.self_test().await.unwrap();
//!     assert!(test.passed(), "self test failed: {test}");
//!
//!     // An SGP41 needs about 10 s of conditioning after power-up, and never
//!     // more than that. Space the calls a second apart on real hardware.
//!     for _ in 0..10 {
//!         sensor.execute_conditioning().await.unwrap();
//!     }
//!
//!     let measurement = sensor
//!         .measure_raw_signals_with_compensation(Compensation::from_milli(21_500, 43_000))
//!         .await
//!         .unwrap();
//!     println!("VOC {}, NOx {:?}", measurement.voc(), measurement.nox());
//!
//!     sensor.heater_disable().await.unwrap();
//!     let (_i2c, _delay) = sensor.release();
//! });
//! ```
//!
//! See `examples/asynchronous.rs` for the same sequence as a program that runs.

use crate::is_nack;
use crate::{
    command::Command, Compensation, DeviceVariant, RawMeasurement, Sgp40, Sgp41, TestResult,
    Variant, I2C_ADDRESS, MEASUREMENT_RETRY_WAIT_US,
};
use core::{fmt, marker::PhantomData};
use embedded_hal_async::i2c::SevenBitAddress;
use sensirion_core::{asynchronous::SensirionI2c, Error};

/// An async driver for the SGP4x.
///
/// `V` is the sensor being driven, either [`Sgp41`] (the default) or
/// [`Sgp40`]. It decides the measurement command, how long the
/// measurement takes and how many signals come back, so pick it when
/// constructing the driver:
///
/// ```rust,no_run
/// # use sensirion_sgp4x::{asynchronous::Sgp4x, Sgp40};
/// # use embedded_hal_mock::eh1::{delay::NoopDelay, i2c};
/// let sgp40: Sgp4x<_, _, Sgp40> = Sgp4x::new(i2c::Mock::new(&[]), NoopDelay::new());
/// let (_i2c, _delay) = sgp40.release();
/// ```
///
/// The SGP41's conditioning command is only available on
/// `Sgp4x<_, _, Sgp41>`, so it cannot be sent to an SGP40 that would not
/// understand it.
pub struct Sgp4x<I2C, D, V = Sgp41> {
    i2c: I2C,
    address: SevenBitAddress,
    delay: D,
    variant: PhantomData<V>,
}

impl<I2C, D, V> SensirionI2c<I2C, D> for Sgp4x<I2C, D, V>
where
    I2C: embedded_hal_async::i2c::I2c,
    D: embedded_hal_async::delay::DelayNs,
    V: DeviceVariant,
{
    fn i2c(&mut self) -> &mut I2C {
        &mut self.i2c
    }

    fn address(&self) -> SevenBitAddress {
        self.address
    }

    fn delay(&mut self) -> &mut D {
        &mut self.delay
    }
}

/// A asynchronous driver for an SGP40.
///
/// Spelling the variant out as a type lets `new` infer it:
/// `Sgp40Driver::new(i2c, delay)`. The `V = Sgp41` default on [`Sgp4x`] only
/// applies in type position, not to inference.
pub type Sgp40Driver<I2C, D> = Sgp4x<I2C, D, Sgp40>;

/// Async driver for an SGP41, the shape [`Sgp4x`] defaults to.
pub type Sgp41Driver<I2C, D> = Sgp4x<I2C, D, Sgp41>;

impl<I2C, D, V: DeviceVariant> fmt::Debug for Sgp4x<I2C, D, V> {
    /// Reports the address and the variant. The bus and delay providers are
    /// left out deliberately, so that printing a driver does not require
    /// `I2C: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sgp4x")
            .field("address", &self.address)
            .field("variant", &V::VARIANT)
            .finish_non_exhaustive()
    }
}

impl<I2C, D, V: DeviceVariant> Sgp4x<I2C, D, V> {
    /// Releases the I2C bus and delay provider.
    pub fn release(self) -> (I2C, D) {
        (self.i2c, self.delay)
    }

    /// Reinterprets the driver as talking to a different sensor in the
    /// family, keeping the bus, the address and the delay provider.
    pub fn into_variant<W: DeviceVariant>(self) -> Sgp4x<I2C, D, W> {
        Sgp4x {
            i2c: self.i2c,
            address: self.address,
            delay: self.delay,
            variant: PhantomData,
        }
    }
}

impl<I2C, D, V> Sgp4x<I2C, D, V>
where
    I2C: embedded_hal_async::i2c::I2c,
    D: embedded_hal_async::delay::DelayNs,
    V: DeviceVariant,
{
    /// Instantiate a new async SGP4x device driver at
    /// [`I2C_ADDRESS`].
    pub fn new(i2c: I2C, delay: D) -> Self {
        Self::new_with_address(i2c, I2C_ADDRESS, delay)
    }

    /// Instantiate a new async SGP4x device driver at a raw 7-bit address,
    /// for buses that translate addresses.
    pub fn new_with_address(i2c: I2C, address: SevenBitAddress, delay: D) -> Self {
        Self {
            i2c,
            address,
            delay,
            variant: PhantomData,
        }
    }

    /// Measure the raw signal(s) using the datasheet's default compensation
    /// of 50 %RH and 25 °C.
    ///
    /// An SGP40 returns [`RawMeasurement::Partial`], an SGP41
    /// [`RawMeasurement::Full`]. The sensor keeps heating after a
    /// measurement; call [`heater_disable`](Self::heater_disable) when done.
    pub async fn measure_raw_signals(&mut self) -> Result<RawMeasurement, Error<I2C::Error>> {
        self.measure_raw_signals_with_compensation(Compensation::DEFAULT)
            .await
    }

    /// Measure the raw signal(s), compensated against an ambient humidity
    /// and temperature from another sensor.
    ///
    /// An SGP40 returns [`RawMeasurement::Partial`], an SGP41
    /// [`RawMeasurement::Full`]. The sensor keeps heating after a
    /// measurement; call [`heater_disable`](Self::heater_disable) when done.
    pub async fn measure_raw_signals_with_compensation(
        &mut self,
        compensation: Compensation,
    ) -> Result<RawMeasurement, Error<I2C::Error>> {
        let command = Command::MeasureRawSignals(V::VARIANT);
        match V::VARIANT {
            Variant::Sgp40 => {
                let mut buffer = [0u8; 3];
                self.read_measurement(command, &compensation.args(), &mut buffer)
                    .await?;
                Ok(RawMeasurement::from_voc_word(&buffer))
            }
            Variant::Sgp41 => {
                let mut buffer = [0u8; 6];
                self.read_measurement(command, &compensation.args(), &mut buffer)
                    .await?;
                Ok(RawMeasurement::from_voc_nox_words(&buffer))
            }
        }
    }

    /// Run the built-in self test of the hotplate and the MOx material.
    ///
    /// The result is a set of failure flags; an empty set means the sensor
    /// passed (see [`TestResult::passed`]). Only the SGP41 says which pixel
    /// failed; an SGP40 reports a plain pass or fail.
    pub async fn self_test(&mut self) -> Result<TestResult, Error<I2C::Error>> {
        let mut buffer = [0u8; 3];
        self.read_command(Command::ExecuteSelfTest, &mut buffer)
            .await?;
        Ok(TestResult::from_words(V::VARIANT, &buffer))
    }

    /// Turn the hotplate off and return the sensor to idle (34 µA typical).
    ///
    /// This is a trade-off, not free power saving. Afterwards an SGP41 must
    /// be conditioned again ([`execute_conditioning`](Sgp4x::execute_conditioning))
    /// before measuring, and the datasheet notes that keeping the heater on
    /// with a measurement about once a second spares the NOx signal a long
    /// run-in. The Gas Index Algorithm likewise expects 1 s sampling.
    pub async fn heater_disable(&mut self) -> Result<(), Error<I2C::Error>> {
        self.write_command(Command::HeaterDisable).await
    }

    /// Read the sensor's unique 48-bit serial number.
    pub async fn serial_number(&mut self) -> Result<u64, Error<I2C::Error>> {
        let mut buffer = [0u8; 9];
        self.read_command(Command::SerialNumberFetch, &mut buffer)
            .await?;
        Ok(u64::from_be_bytes([
            0, 0, buffer[0], buffer[1], buffer[3], buffer[4], buffer[6], buffer[7],
        ]))
    }
}

impl<I2C, D, V> Sgp4x<I2C, D, V>
where
    I2C: embedded_hal_async::i2c::I2c,
    D: embedded_hal_async::delay::DelayNs,
    V: DeviceVariant,
{
    /// Sends a measurement command, waits its execution time, and reads the
    /// result, reading once more after [`MEASUREMENT_RETRY_WAIT_US`] if the
    /// sensor NACKs the first read because it is still measuring.
    async fn read_measurement(
        &mut self,
        command: Command,
        args: &[u16],
        buffer: &mut [u8],
    ) -> Result<(), Error<I2C::Error>> {
        self.write_command_with_args(command, args).await?;
        match self.read_response(buffer).await {
            Err(Error::I2c(error)) if is_nack(&error) => {
                self.delay.delay_us(MEASUREMENT_RETRY_WAIT_US).await;
                self.read_response(buffer).await
            }
            result => result,
        }
    }

    /// Reads and CRC-checks a response, without sending a command first.
    async fn read_response(&mut self, buffer: &mut [u8]) -> Result<(), Error<I2C::Error>> {
        sensirion_i2c::i2c_async::read_words_with_crc(&mut self.i2c, self.address, buffer)
            .await
            .map_err(Error::from)
    }
}

impl<I2C, D> Sgp4x<I2C, D, Sgp41>
where
    I2C: embedded_hal_async::i2c::I2c,
    D: embedded_hal_async::delay::DelayNs,
{
    /// Condition the VOC pixel by running it at the NOx pixel's operating
    /// temperature, returning the VOC raw signal.
    ///
    /// The datasheet asks for conditioning before the first
    /// [`measure_raw_signals`](Self::measure_raw_signals) after every
    /// power-up *and* every [`heater_disable`](Self::heater_disable), for
    /// 10 s and never longer: running the NOx pixel at its conditioning
    /// temperature past 10 s can damage the sensing material.
    ///
    /// Sensirion's reference driver calls this once a second, ten times,
    /// then starts measuring, rather than back to back. Time the 10 s from
    /// the first call. The command always carries the default compensation
    /// parameters, as the datasheet specifies.
    pub async fn execute_conditioning(&mut self) -> Result<RawMeasurement, Error<I2C::Error>> {
        let mut buffer = [0u8; 3];
        self.read_measurement(
            Command::ExecuteConditioning,
            &Compensation::DEFAULT.args(),
            &mut buffer,
        )
        .await?;
        Ok(RawMeasurement::from_voc_word(&buffer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sgp40_self_test_response, word_with_crc};
    use assert_matches::assert_matches;
    use core::ops::AsyncFnOnce;
    use embedded_hal_async::i2c::{ErrorKind, NoAcknowledgeSource};
    use embedded_hal_mock::eh1::{
        delay::{CheckedDelay, Transaction as DelayTransaction},
        i2c::{Mock as I2cMock, Transaction},
    };
    use sensirion_core::SensirionCommand;

    type TestDevice<'a, V> = Sgp4x<&'a mut I2cMock, &'a mut CheckedDelay, V>;

    /// Run `action` against a driver backed by mocks that verify both the bus
    /// traffic and every delay the driver performs.
    fn run<V: DeviceVariant, T: AsyncFnOnce(TestDevice<V>)>(
        i2c_expectations: &[Transaction],
        delay_expectations: &[DelayTransaction],
        action: T,
    ) {
        let mut i2c = I2cMock::new(i2c_expectations);
        let mut delay = CheckedDelay::new(delay_expectations);
        futures::executor::block_on(action(Sgp4x::new(&mut i2c, &mut delay)));
        i2c.done();
        delay.done();
    }

    fn write(command: Command, args: &[u16]) -> Transaction {
        let mut bytes = command.code().to_be_bytes().to_vec();
        args.iter()
            .for_each(|&arg| bytes.extend(word_with_crc(arg)));
        Transaction::write(I2C_ADDRESS, bytes)
    }

    fn read(words: &[u16]) -> Transaction {
        let bytes: Vec<u8> = words.iter().flat_map(|&word| word_with_crc(word)).collect();
        Transaction::read(I2C_ADDRESS, bytes)
    }

    fn wait_ms(milliseconds: u32) -> DelayTransaction {
        DelayTransaction::delay_ns(milliseconds * 1_000_000)
    }

    fn nack() -> ErrorKind {
        ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address)
    }

    #[test]
    fn test_new_uses_the_default_address() {
        run::<Sgp41, _>(
            &[write(Command::HeaterDisable, &[])],
            &[wait_ms(1)],
            async |mut device| device.heater_disable().await.unwrap(),
        );
    }

    #[test]
    fn test_new_accepts_raw_address() {
        let mut i2c = I2cMock::new(&[Transaction::write(0x58, vec![0x36, 0x15])]);
        let mut delay = CheckedDelay::new(&[wait_ms(1)]);
        let mut device: Sgp4x<_, _, Sgp41> = Sgp4x::new_with_address(&mut i2c, 0x58, &mut delay);
        futures::executor::block_on(device.heater_disable()).unwrap();
        let (i2c, delay) = device.release();
        i2c.done();
        delay.done();
    }

    #[test]
    fn test_serial_number() {
        run::<Sgp40, _>(
            &[
                write(Command::SerialNumberFetch, &[]),
                read(&[0x0001, 0x2345, 0x6789]),
            ],
            &[wait_ms(1)],
            async |mut device| assert_eq!(device.serial_number().await.unwrap(), 0x0001_2345_6789),
        );
    }

    #[test]
    fn test_self_test_passed() {
        run::<Sgp41, _>(
            &[
                write(Command::ExecuteSelfTest, &[]),
                Transaction::read(I2C_ADDRESS, TestResult::empty().into()),
            ],
            &[wait_ms(320)],
            async |mut device| assert!(device.self_test().await.unwrap().passed()),
        );
    }

    #[test]
    fn test_self_test_reports_failures() {
        let failures = TestResult::VOC_FAILURE | TestResult::NOX_FAILURE;
        run::<Sgp41, _>(
            &[
                write(Command::ExecuteSelfTest, &[]),
                Transaction::read(I2C_ADDRESS, failures.into()),
            ],
            &[wait_ms(320)],
            async |mut device| {
                let result = device.self_test().await.unwrap();
                assert!(!result.passed());
                assert!(result.voc_failure());
                assert!(result.nox_failure());
            },
        );
    }

    #[test]
    fn test_sgp40_self_test() {
        // The SGP40 reports pass or fail in the high byte, not per-pixel bits.
        run::<Sgp40, _>(
            &[
                write(Command::ExecuteSelfTest, &[]),
                Transaction::read(I2C_ADDRESS, sgp40_self_test_response(true)),
            ],
            &[wait_ms(320)],
            async |mut device| assert!(device.self_test().await.unwrap().passed()),
        );

        run::<Sgp40, _>(
            &[
                write(Command::ExecuteSelfTest, &[]),
                Transaction::read(I2C_ADDRESS, sgp40_self_test_response(false)),
            ],
            &[wait_ms(320)],
            async |mut device| {
                let result = device.self_test().await.unwrap();
                assert!(!result.passed());
                assert!(result.voc_failure());
            },
        );
    }

    #[test]
    fn test_sgp40_measure_raw_signals() {
        run::<Sgp40, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp40),
                    &[0x8000, 0x6666],
                ),
                read(&[44]),
            ],
            // The SGP40 heats one pixel, so 30 ms rather than the SGP41's 50.
            &[wait_ms(30)],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Ok(RawMeasurement::Partial { voc: 44 })
                )
            },
        );
    }

    #[test]
    fn test_sgp41_measure_raw_signals() {
        run::<Sgp41, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp41),
                    &[0x8000, 0x6666],
                ),
                read(&[44, 66]),
            ],
            &[wait_ms(50)],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Ok(RawMeasurement::Full { voc: 44, nox: 66 })
                )
            },
        );
    }

    #[test]
    fn test_measure_raw_signals_with_compensation_sends_humidity_first() {
        let compensation = Compensation::from_milli(50_000, 50_000);
        run::<Sgp41, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp41),
                    // Relative humidity precedes temperature on the wire.
                    &[
                        compensation.humidity_ticks(),
                        compensation.temperature_ticks(),
                    ],
                ),
                read(&[44, 66]),
            ],
            &[wait_ms(50)],
            async |mut device| {
                assert_matches!(
                    device
                        .measure_raw_signals_with_compensation(compensation)
                        .await,
                    Ok(RawMeasurement::Full { voc: 44, nox: 66 })
                )
            },
        );
    }

    #[test]
    fn test_measure_raw_signals_bad_crc() {
        let mut response: Vec<u8> = RawMeasurement::Partial { voc: 44 }.into();
        response[2] ^= 0xff;
        run::<Sgp40, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp40),
                    &[0x8000, 0x6666],
                ),
                Transaction::read(I2C_ADDRESS, response),
            ],
            &[wait_ms(30)],
            async |mut device| assert_matches!(device.measure_raw_signals().await, Err(Error::Crc)),
        );
    }

    #[test]
    fn test_measure_raw_signals_nack() {
        run::<Sgp41, _>(
            &[write(
                Command::MeasureRawSignals(Variant::Sgp41),
                &[0x8000, 0x6666],
            )
            .with_error(nack())],
            // The write failed, so the driver must not wait out the
            // measurement.
            &[],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Err(Error::I2c(ErrorKind::NoAcknowledge(
                        NoAcknowledgeSource::Address
                    )))
                )
            },
        );
    }

    #[test]
    fn test_measure_raw_signals_retries_a_nacked_read() {
        // The sensor NACKs while it is still measuring; the driver waits a
        // little longer and reads once more.
        run::<Sgp41, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp41),
                    &[0x8000, 0x6666],
                ),
                Transaction::read(I2C_ADDRESS, vec![0; 6]).with_error(nack()),
                read(&[44, 66]),
            ],
            &[wait_ms(50), wait_ms(5)],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Ok(RawMeasurement::Full { voc: 44, nox: 66 })
                )
            },
        );
    }

    #[test]
    fn test_execute_conditioning_retries_a_nacked_read() {
        run::<Sgp41, _>(
            &[
                write(Command::ExecuteConditioning, &[0x8000, 0x6666]),
                Transaction::read(I2C_ADDRESS, vec![0; 3]).with_error(nack()),
                read(&[44]),
            ],
            &[wait_ms(50), wait_ms(5)],
            async |mut device| {
                assert_matches!(
                    device.execute_conditioning().await,
                    Ok(RawMeasurement::Partial { voc: 44 })
                )
            },
        );
    }

    #[test]
    fn test_measure_raw_signals_retries_only_once() {
        run::<Sgp40, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp40),
                    &[0x8000, 0x6666],
                ),
                Transaction::read(I2C_ADDRESS, vec![0; 3]).with_error(nack()),
                Transaction::read(I2C_ADDRESS, vec![0; 3]).with_error(nack()),
            ],
            &[wait_ms(30), wait_ms(5)],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Err(Error::I2c(ErrorKind::NoAcknowledge(_)))
                )
            },
        );
    }

    #[test]
    fn test_measure_raw_signals_does_not_retry_other_errors() {
        // A CRC failure is bad data, not a busy sensor: no second read.
        let mut response: Vec<u8> = RawMeasurement::Partial { voc: 44 }.into();
        response[2] ^= 0xff;
        run::<Sgp40, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp40),
                    &[0x8000, 0x6666],
                ),
                Transaction::read(I2C_ADDRESS, response),
            ],
            &[wait_ms(30)],
            async |mut device| assert_matches!(device.measure_raw_signals().await, Err(Error::Crc)),
        );
    }

    #[test]
    fn test_sgp41_execute_conditioning() {
        run::<Sgp41, _>(
            &[
                write(Command::ExecuteConditioning, &[0x8000, 0x6666]),
                read(&[44]),
            ],
            &[wait_ms(50)],
            async |mut device| {
                assert_matches!(
                    device.execute_conditioning().await,
                    Ok(RawMeasurement::Partial { voc: 44 })
                )
            },
        );
    }

    #[test]
    fn test_into_variant() {
        run::<Sgp41, _>(
            &[
                write(
                    Command::MeasureRawSignals(Variant::Sgp41),
                    &[0x8000, 0x6666],
                ),
                read(&[44, 66]),
                write(
                    Command::MeasureRawSignals(Variant::Sgp40),
                    &[0x8000, 0x6666],
                ),
                read(&[44]),
            ],
            &[wait_ms(50), wait_ms(30)],
            async |mut device| {
                assert_matches!(
                    device.measure_raw_signals().await,
                    Ok(RawMeasurement::Full { voc: 44, nox: 66 })
                );

                let mut device = device.into_variant::<Sgp40>();
                assert_matches!(
                    device.measure_raw_signals().await,
                    Ok(RawMeasurement::Partial { voc: 44 })
                );
            },
        );
    }
}
