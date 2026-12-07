# sensirion-sgp4x

This is a platform agnostic driver for Sensirion SGP4x series of VOC and NOx sensors using traits from [`embedded-hal`](https://docs.rs/embedded-hal/latest/embedded_hal/) and [`embedded-hal-async`](https://docs.rs/embedded-hal-async/latest/embedded_hal_async/) to allow generalized use on any [`no_std`](https://docs.rust-embedded.org/book/intro/no-std.html) platform. It provides both a blocking interface by default and
an asynchronous interface by enabling the `embedded-hal-async` feature.

## Device

The SGP4x family of digital gas sensors, including the SGP40 and SGP41, is designed for seamless integration into air purifiers and demand-controlled ventilation systems. Leveraging Sensirion’s CMOSens® technology, these sensors offer a complete, easy-to-use solution on a single chip, featuring a digital I<sup>2</sup>C interface and temperature-controlled micro hotplates. The SGP40 provides a humidity-compensated VOC-based indoor air quality signal, which can be processed using Sensirion’s Gas Index Algorithm to generate a VOC Index. The SGP41 expands on this functionality by delivering both VOC and NOx-based indoor air quality signals, enabling more comprehensive air quality monitoring.

| Model  | Measures  | Humidity Compensation | Output | Best For |
|--------|----------|----------------------|--------|---------|
| **SGP40** | VOCs | Yes | VOC raw signal (processed into VOC Index) | Air purifiers, HVAC, demand-controlled ventilation |
| **SGP41** | VOCs + NOx | Yes | VOC and NOx raw signals (processed into VOC & NOx Indexes) | Advanced air quality monitoring, smart homes |

> [!IMPORTANT]
> The sensor returns *raw signals*, not an air quality index. Converting them to the VOC and NOx indexes the datasheet talks about takes Sensirion's Gas Index Algorithm, which is deliberately out of scope here: it is stateful signal processing, not a bus driver. Use [`gas-index-algorithm`](https://crates.io/crates/gas-index-algorithm) (an unofficial `no_std` Rust port) or bind Sensirion's own [C implementation](https://github.com/Sensirion/gas-index-algorithm).

> [!NOTE]
> The hotplate keeps heating after a measurement, and it is what makes the SGP4x draw current. `heater_disable` returns the sensor to idle, but it is not free: an SGP41 has to be conditioned again before its next measurement, and Sensirion recommends measuring about once a second with the heater left on, which spares the NOx signal a long run-in.

### Start-up

- Allow the sensor 0.6 ms after power-up before the first command.
- An SGP41 needs conditioning after every power-up and every `heater_disable`: about 10 s, **never longer**, which can damage the sensing material. See the loop in the example below.
- If you are not feeding the Gas Index Algorithm, discard the first reading of each signal.

- [SGP40 datasheet](https://sensirion.com/media/documents/296373BB/6203C5DF/Sensirion_Gas_Sensors_Datasheet_SGP40.pdf)
- [SGP41 datasheet](https://sensirion.com/media/documents/5FE8673C/61E96F50/Sensirion_Gas_Sensors_Datasheet_SGP41.pdf)

## Capabilities

| Command                                   | Blocking  | Async |
| ----------------------------------------- | --------- | ----- |
| Execute conditioning (SGP41 only)         | ✅        | ✅    |
| Measure raw signals                       | ✅        | ✅    |
| Measure raw signals w/compensation        | ✅        | ✅    |
| Raw / integer (no floating point) compensation | ✅   | ✅    |
| Execute self test                         | ✅        | ✅    |
| Disable heater                            | ✅        | ✅    |
| Serial number                             | ✅        | ✅    |

## Feature flags

| Feature              | Default | Effect |
| -------------------- | ------- | ------ |
| `measurements`       | yes     | `Compensation::new` and the `measurements` crate it is built on. Turn it off to drop `measurements` and the `libm` it pulls in; `Compensation::from_milli` and `from_ticks` stay available, so a target without an FPU need not pay for one. |
| `embedded-hal-async` | no      | The `asynchronous` module, mirroring `blocking` over `embedded-hal-async`. |
| `log`                | no      | Bus tracing from `sensirion-core`. This crate logs nothing of its own. |

## Variants

The driver tracks which sensor it talks to in its type: `Sgp4x<I2C, D, Sgp41>` (the default) or
`Sgp4x<I2C, D, Sgp40>`, for which `Sgp41Driver` and `Sgp40Driver` are aliases. The variant
decides the command code, how long a measurement takes and how many signals come back — an
SGP40 measurement yields `RawMeasurement::Partial` (VOC only), an SGP41 measurement
`RawMeasurement::Full` (VOC and NOx). The SGP41-only conditioning command is not callable on an
SGP40 driver, and `into_variant` converts between the two if a board can be populated with
either sensor.

## Usage

Both halves of the driver are documented and runnable: the `blocking` and
`asynchronous` module docs each carry a worked example, and
the `examples/` directory has the same sequence as two programs you can run
against a mocked bus —

```text
cargo run --example blocking
cargo run --example asynchronous --features embedded-hal-async
```

### Blocking

```rust,no_run
use sensirion_sgp4x::{blocking::Sgp41Driver, Compensation};
use embedded_hal::delay::DelayNs;
use embedded_hal_mock::eh1::{delay::NoopDelay, i2c};
use measurements::{Humidity, Temperature};

fn main() {
    // Create the I2C device from the chosen embedded-hal implementation,
    // in this case embedded_hal_mock
    let i2c = i2c::Mock::new(&[]);

    // Create the sensor (or `Sgp40Driver::new(..)` for an SGP40, or
    // `Sgp41Driver::new_with_address(i2c, 0x59, delay)` for a translated bus)
    let mut sensor = Sgp41Driver::new(i2c, NoopDelay::new());

    // Check the hotplate and the MOx material before trusting a reading
    let test = sensor.self_test().expect("Unable to run the self test");
    assert!(test.passed(), "self test failed: {test}");

    // The SGP41 wants 10 s of conditioning after power-up, and never more.
    // Like Sensirion's reference driver, condition once a second, ten times;
    // each call takes ~50 ms, so the waits are trimmed to keep the total
    // under 10 s from the first call.
    let mut timer = NoopDelay::new();
    for _ in 0..10 {
        sensor.execute_conditioning().expect("Unable to condition");
        timer.delay_ms(940);
    }

    // Measure with the default compensation of 50 %RH and 25 °C
    let measurement = sensor.measure_raw_signals().expect("Unable to get measurement");
    println!("VOC: {}, NOx: {:?}", measurement.voc(), measurement.nox());

    // Or compensate with a reading from a nearby humidity sensor. Without
    // floating point, `Compensation::from_milli(21_500, 43_000)` takes the
    // same reading as thousandths of a degree / percent.
    let compensation = Compensation::new(
        Temperature::from_celsius(21.5),
        Humidity::from_percent(43.0),
    );
    let measurement = sensor
        .measure_raw_signals_with_compensation(compensation)
        .expect("Unable to get measurement");
    println!("VOC: {}", measurement.voc());

    // Stop heating, then hand the bus back
    sensor.heater_disable().expect("Unable to disable the heater");
    let (_i2c, _delay) = sensor.release();
}
```

### Async

Enable the `embedded-hal-async` feature and the API is the same, awaited:
`sensirion_sgp4x::asynchronous::Sgp41Driver` in place of the blocking one. The
[module's documentation](https://docs.rs/sensirion-sgp4x/latest/sensirion_sgp4x/asynchronous/)
carries a full worked example, and `examples/asynchronous.rs` is the blocking
example with `.await` added — diffing the two shows the entire difference.

## Alternatives

Other SGP4x crates on crates.io, as of December 2026. Pick whichever fits your project.

| | `sensirion-sgp4x` | [`sgp40`](https://crates.io/crates/sgp40) | [`sgp4x`](https://crates.io/crates/sgp4x) | [`sgp41`](https://crates.io/crates/sgp41) |
|---|---|---|---|---|
| SGP40 | ✅ | ✅ | — | — |
| SGP41 (VOC + NOx) | ✅ | — | ✅ | ✅ |
| `embedded-hal` | 1.0 | 1.0 | 1.0 | 0.2 |
| Async (`embedded-hal-async`) | ✅ | — | — | — |
| Compensation without floating point | ✅ | ✅ | ✅ | ✅ |
| Compensation from `measurements` types | ✅ | — | — | — |
| Self-test reports which pixel failed | ✅ | — | — | ✅ |
| VOC/NOx index built in | — ¹ | VOC (fixed-point) | VOC + NOx (float) | — |

¹ The driver returns raw signals only. The Gas Index Algorithm keeps state that you may
want to own yourself, for example to save it across deep sleep or to set your own
sampling interval. Pair this crate with
[`gas-index-algorithm`](https://crates.io/crates/gas-index-algorithm) to get indexes.
