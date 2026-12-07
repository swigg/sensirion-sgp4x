//! The async driver, start to finish, against a mocked I2C bus so that it
//! runs anywhere:
//!
//! ```text
//! cargo run --example asynchronous --features embedded-hal-async
//! ```
//!
//! This is `examples/blocking.rs` with `.await` added and the body moved into
//! an async block — diff the two. `futures`' executor stands in for a real
//! runtime here; on a target this would be an embassy task.
//!
//! On real hardware, replace `i2c::Mock` with your platform's
//! `embedded-hal-async` I2C bus and `NoopDelay` with its delay provider.

use embedded_hal_mock::eh1::{delay::NoopDelay, i2c::Mock as I2cMock};
use sensirion_sgp4x::asynchronous::Sgp41Driver;

#[path = "shared/transactions.rs"]
mod transactions;

use transactions::{compensation, expectations, CONDITIONING_CYCLES};

fn main() {
    let mut i2c = I2cMock::new(&expectations());

    futures::executor::block_on(async {
        let mut sensor = Sgp41Driver::new(&mut i2c, NoopDelay::new());

        // ---- everything below is what you write on real hardware --------

        println!(
            "serial number: {:#014x}",
            sensor.serial_number().await.unwrap()
        );

        let test = sensor.self_test().await.unwrap();
        assert!(test.passed(), "self test failed: {test}");
        println!("self test: passed");

        // The SGP41's VOC pixel needs conditioning after power-up before its
        // readings mean anything. On hardware, await a ~1 s timer between
        // these rather than running them back to back.
        for cycle in 1..=CONDITIONING_CYCLES {
            let conditioning = sensor.execute_conditioning().await.unwrap();
            println!(
                "conditioning {cycle}/{CONDITIONING_CYCLES}: VOC {}",
                conditioning.voc()
            );
        }

        // Compensating against a nearby humidity reading is what makes the
        // raw signals comparable over time; `measure_raw_signals()` would use
        // the datasheet's 50 %RH / 25 °C defaults instead.
        let measurement = sensor
            .measure_raw_signals_with_compensation(compensation())
            .await
            .unwrap();
        println!(
            "VOC {}, NOx {}",
            measurement.voc(),
            measurement.nox().expect("an SGP41 reports NOx")
        );

        // Feed those raw signals to the Gas Index Algorithm to get VOC and
        // NOx indexes; this crate deliberately stops at the bus.

        sensor.heater_disable().await.unwrap();

        // ---- end of the part that is the same on hardware ---------------
    });

    i2c.done();
}
