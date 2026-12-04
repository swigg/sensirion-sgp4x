# Changelog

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
