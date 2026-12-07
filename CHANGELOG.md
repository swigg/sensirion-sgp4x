# Changelog

## 0.2.1 - 2026-12-07

Datasheet conformance fixes, checked against the SGP40 and SGP41 datasheets,
Sensirion's reference C drivers and ESPHome's `sgp4x` component.

- `TestResult::passed` now looks only at bits 0 and 1 of an SGP41 self test,
  as the datasheet specifies. Bits 2 and 3 are still kept, now readable via
  `TestResult::undefined_bits`, because Sensirion's reference driver documents
  all four low bits as results; previously any of them set failed the test.
  The high byte is ignored for any value, not only 0xd4.
- Compensation conversions round to the nearest tick instead of truncating,
  so 50 %RH / 25 °C produce exactly the datasheet's 0x8000 / 0x6666 and
  `Compensation::from_milli(25_000, 50_000) == Compensation::DEFAULT`.
- Measurement and conditioning reads are retried once, 5 ms later, if the
  sensor NACKs them because it is still busy, as the datasheet's polling
  guidance allows. `sensirion-i2c` is now a direct dependency for this.
- The README's conditioning example ran 200 back-to-back calls, which
  overshoots the datasheet's 10 s maximum. It now conditions once a second,
  ten times, like Sensirion's reference driver.
- Depends on the published `sensirion-core` 0.2.0 from crates.io rather than
  a git revision of it, so the repo builds what a downstream gets. This is
  what `cargo publish` was already emitting, so the dependency is unchanged
  for anyone using 0.2.0 of this crate.
- The `blocking` and `asynchronous` modules each carry a worked example in
  their documentation, so both halves of the driver are shown rather than
  only the blocking one in the README. Both are doctested.
- Added `examples/blocking.rs` and `examples/asynchronous.rs`: the same
  sequence as runnable programs against a mocked bus, differing only by
  `.await`. They assert the exact bus traffic they expect and CI runs them,
  so a command code or argument order drifting breaks the build.
- Documented that an SGP41 must be conditioned again after `heater_disable`,
  the cost of turning the heater off, the 0.6 ms power-up time, and discarding
  the first reading when not using the Gas Index Algorithm.

## 0.2.0 - 2026-12-04

First tagged release. The version starts at 0.2.0 rather than 0.1.0 to line
up with sensirion-core, whose traits this driver implements; the 0.1.0 in the
manifest was never published.

- Blocking and `embedded-hal-async` drivers over the same command set, the
  async half behind the `embedded-hal-async` feature.
- Fixed the compensated measurement sending its arguments in the wrong order.
  The datasheet puts relative humidity first and temperature second; the
  driver had them the other way round, so every compensated reading was
  compensated against nonsense. `Compensation` now owns that ordering.
- Fixed the SGP40's measurement wait, which was 50 ms (the SGP41's figure)
  when compensation was supplied and 30 ms when it was not, for what is the
  same command on the wire. It is 30 ms either way.
- Fixed `new_with_variant::<T>` ignoring its type argument and always
  building an SGP41 driver. Variant selection is now part of the type:
  `Sgp4x::<_, _, Sgp40>::new(i2c, delay)`, with `Sgp41` as the default.
- `DeviceVariant` is sealed and carries a runtime `Variant` tag, so command
  codes, timings and response lengths follow from the type. The command enum
  no longer has a placeholder variant or panicking conversions for
  combinations that do not exist, such as conditioning on an SGP40.
- `new` takes the bus and a delay, `new_with_address` a raw 7-bit address for
  translated buses, and `release` hands the bus and delay back.
- Compensation is a value type: `Compensation::DEFAULT` for the datasheet's
  50 %RH / 25 °C, `new` from `measurements` types, `from_milli` and
  `from_ticks` for targets without a floating-point unit.
- `RawMeasurement` has `voc`/`nox` accessors and is parsed from fixed-size
  responses instead of a `From<impl AsRef<[u8]>>` that panicked on an
  unexpected length.
- Fixed self-test parsing, which treated the whole response word as flags.
  The two sensors do not answer alike: the SGP41 puts a flag per pixel in the
  low byte behind a fixed `0xd4`, while the SGP40 answers `0xd400` for pass
  and `0x4b00` for fail. The old reading left the `0xd4` as unknown flags, so
  no SGP4x ever compared equal to "passed", and an SGP40 failure set neither
  flag. `TestResult` now decodes per variant and gained `passed`.
- No heap allocation: the `bytes` dependency and the `alloc` it pulled in
  under `debug_assertions` are gone, and `#![no_std]` holds outside of tests.
- Tests check the driver's delays as well as its bus traffic, including that
  a failed write does not wait out a measurement.
- `Compensation::new` and the `measurements` dependency it is built on sit
  behind the default-on `measurements` feature, so a target without an FPU can
  drop `measurements` and `libm` and use the integer constructors instead.
- The drivers implement `Debug` without requiring it of the bus or the delay
  provider, and `Sgp40Driver`/`Sgp41Driver` aliases let `new` infer the
  variant without a type annotation.
- `Variant` is `#[non_exhaustive]`, so another sensor of the family can be
  added later without a breaking change.
- Renamed `DEFAULT_I2C_ADDRESS` to `I2C_ADDRESS`: the SGP4x has no address
  pin, so there was never a non-default address to contrast it with.
- Dropped the direct `log` dependency. Nothing here logs; the `log` feature
  only forwards to sensirion-core's bus tracing, which is all it ever did.
- Release scaffolding: crates.io metadata, a Nix dev shell replacing the
  devcontainer, a pinned stable toolchain, a `cargo-deny` policy in
  `deny.toml`, a release checklist in `RELEASING.md`, and CI that enforces
  formatting, clippy over all three feature configurations, docs, bare-metal
  `no_std` builds, the declared MSRV, semver and the supply chain.
