//! The blocking driver, start to finish, against a mocked I2C bus so that it
//! runs anywhere:
//!
//! ```text
//! cargo run --example blocking
//! ```
//!
//! On real hardware, replace `i2c::Mock` with your platform's I2C bus
//! (`linux_embedded_hal::I2cdev`, `esp_hal::i2c::I2c`, …) and `NoopDelay`
//! with its delay provider. Everything between the two rules below is
//! unchanged by that swap. `examples/asynchronous.rs` is the same sequence
//! awaited — diff the two to see exactly what the async half costs you.

use embedded_hal_mock::eh1::{delay::NoopDelay, i2c::Mock as I2cMock};
use sensirion_sgp4x::blocking::Sgp41Driver;

#[path = "shared/transactions.rs"]
mod transactions;

use transactions::{compensation, expectations, CONDITIONING_CYCLES};

fn main() {
    let mut i2c = I2cMock::new(&expectations());
    let mut sensor = Sgp41Driver::new(&mut i2c, NoopDelay::new());

    // ---- everything below is what you write on real hardware ------------

    println!("serial number: {:#014x}", sensor.serial_number().unwrap());

    let test = sensor.self_test().unwrap();
    assert!(test.passed(), "self test failed: {test}");
    println!("self test: passed");

    // The SGP41's VOC pixel needs conditioning after power-up before its
    // readings mean anything. On hardware, sleep ~1 s between these.
    for cycle in 1..=CONDITIONING_CYCLES {
        let conditioning = sensor.execute_conditioning().unwrap();
        println!(
            "conditioning {cycle}/{CONDITIONING_CYCLES}: VOC {}",
            conditioning.voc()
        );
    }

    // Compensating against a nearby humidity reading is what makes the raw
    // signals comparable over time; `measure_raw_signals()` would use the
    // datasheet's 50 %RH / 25 °C defaults instead.
    let measurement = sensor
        .measure_raw_signals_with_compensation(compensation())
        .unwrap();
    println!(
        "VOC {}, NOx {}",
        measurement.voc(),
        measurement.nox().expect("an SGP41 reports NOx")
    );

    // Feed those raw signals to the Gas Index Algorithm to get VOC and NOx
    // indexes; this crate deliberately stops at the bus.

    sensor.heater_disable().unwrap();
    let (i2c, _delay) = sensor.release();

    // ---- end of the part that is the same on hardware -------------------

    i2c.done();
}
