//! Bus traffic for the mocked I2C bus the examples run against.
//!
//! Shared by `examples/blocking.rs` and `examples/asynchronous.rs` so that
//! the only visible difference between them is the `.await`. None of this is
//! needed on real hardware, where the sensor answers for itself: the CRC byte
//! after every word is the sensor's, and the driver checks each one.
//!
//! Not an example target itself — Cargo only picks up `examples/*.rs` and
//! `examples/*/main.rs`.

use embedded_hal_mock::eh1::i2c::Transaction;
use sensirion_i2c::crc8;
use sensirion_sgp4x::{Compensation, I2C_ADDRESS};

/// The datasheet asks for ten seconds of conditioning and no more, so
/// Sensirion's reference driver conditions once a second, ten times.
pub const CONDITIONING_CYCLES: usize = 10;

/// The compensation the examples measure with: 21.5 °C and 43 %RH, as a
/// nearby humidity sensor might report them.
pub fn compensation() -> Compensation {
    Compensation::from_milli(21_500, 43_000)
}

/// The bus traffic the driver is expected to produce, in order.
pub fn expectations() -> Vec<Transaction> {
    let default = Compensation::DEFAULT;

    let mut transactions = vec![
        // Serial number: three words.
        Transaction::write(I2C_ADDRESS, command(0x3682, &[])),
        Transaction::read(I2C_ADDRESS, words(&[0x0000, 0x1234, 0x5678])),
        // Self test: 0xd400 means every test passed.
        Transaction::write(I2C_ADDRESS, command(0x280e, &[])),
        Transaction::read(I2C_ADDRESS, words(&[0xd400])),
    ];

    // Conditioning always carries the default compensation, and answers with
    // the VOC signal alone.
    let conditioning = command(
        0x2612,
        &[default.humidity_ticks(), default.temperature_ticks()],
    );
    for _ in 0..CONDITIONING_CYCLES {
        transactions.push(Transaction::write(I2C_ADDRESS, conditioning.clone()));
        transactions.push(Transaction::read(I2C_ADDRESS, words(&[28_000])));
    }

    transactions.extend([
        // A compensated measurement: humidity ticks first, then temperature.
        Transaction::write(
            I2C_ADDRESS,
            command(
                0x2619,
                &[
                    compensation().humidity_ticks(),
                    compensation().temperature_ticks(),
                ],
            ),
        ),
        Transaction::read(I2C_ADDRESS, words(&[28_123, 17_456])),
        // Heater off.
        Transaction::write(I2C_ADDRESS, command(0x3615, &[])),
    ]);

    transactions
}

/// A command code followed by each argument and its CRC.
fn command(code: u16, args: &[u16]) -> Vec<u8> {
    let mut bytes = code.to_be_bytes().to_vec();
    bytes.extend(words(args));
    bytes
}

/// Words as the sensor sends them: two bytes each, followed by a CRC.
fn words(values: &[u16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| {
            let bytes = value.to_be_bytes();
            [bytes[0], bytes[1], crc8::calculate(&bytes)]
        })
        .collect()
}
