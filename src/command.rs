use core::time::Duration;

use sensirion_core::SensirionCommand;

use crate::Variant;

/// Minimum wait time between two commands.
const MIN_WAIT_BETWEEN_COMMANDS: Duration = Duration::from_millis(1);

/// Enumeration of all possible commands.
///
/// Commands whose code or duration differs between the SGP40 and the SGP41
/// carry the [`Variant`]; [`Command::ExecuteConditioning`] exists only on the
/// SGP41 and is only ever constructed from that driver's impl block.
#[derive(Debug, Copy, Clone)]
pub(crate) enum Command {
    /// Run the VOC pixel at the NOx pixel's operating temperature to
    /// condition it, returning the VOC raw signal (SGP41 only).
    ExecuteConditioning,

    /// Measure the raw signal(s), compensated with the humidity and
    /// temperature sent as arguments.
    MeasureRawSignals(Variant),

    /// Run the built-in self test of the hotplate and the MOx material.
    ExecuteSelfTest,

    /// Turn the hotplate off and return the sensor to idle.
    HeaterDisable,

    /// Read the 48-bit serial number.
    SerialNumberFetch,
}

impl SensirionCommand for Command {
    fn code(&self) -> u16 {
        match *self {
            Command::ExecuteConditioning => 0x2612,
            Command::MeasureRawSignals(Variant::Sgp40) => 0x260f,
            Command::MeasureRawSignals(Variant::Sgp41) => 0x2619,
            Command::ExecuteSelfTest => 0x280e,
            Command::HeaterDisable => 0x3615,
            Command::SerialNumberFetch => 0x3682,
        }
    }

    /// How long to wait after issuing a command before the sensor is ready
    /// for the next bus transaction (result read-out or the next command).
    fn execution_time(&self) -> Duration {
        match *self {
            Command::ExecuteConditioning => Duration::from_millis(50),
            // The SGP40 heats one pixel, the SGP41 two.
            Command::MeasureRawSignals(Variant::Sgp40) => Duration::from_millis(30),
            Command::MeasureRawSignals(Variant::Sgp41) => Duration::from_millis(50),
            Command::ExecuteSelfTest => Duration::from_millis(320),
            Command::HeaterDisable | Command::SerialNumberFetch => MIN_WAIT_BETWEEN_COMMANDS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_codes_match_datasheets() {
        assert_eq!(Command::ExecuteConditioning.code(), 0x2612);
        assert_eq!(Command::MeasureRawSignals(Variant::Sgp40).code(), 0x260f);
        assert_eq!(Command::MeasureRawSignals(Variant::Sgp41).code(), 0x2619);
        assert_eq!(Command::ExecuteSelfTest.code(), 0x280e);
        assert_eq!(Command::HeaterDisable.code(), 0x3615);
        assert_eq!(Command::SerialNumberFetch.code(), 0x3682);
    }

    #[test]
    fn test_execution_times_match_datasheets() {
        assert_eq!(
            Command::ExecuteConditioning.execution_time(),
            Duration::from_millis(50)
        );
        assert_eq!(
            Command::MeasureRawSignals(Variant::Sgp40).execution_time(),
            Duration::from_millis(30)
        );
        assert_eq!(
            Command::MeasureRawSignals(Variant::Sgp41).execution_time(),
            Duration::from_millis(50)
        );
        assert_eq!(
            Command::ExecuteSelfTest.execution_time(),
            Duration::from_millis(320)
        );
        assert_eq!(
            Command::HeaterDisable.execution_time(),
            MIN_WAIT_BETWEEN_COMMANDS
        );
        assert_eq!(
            Command::SerialNumberFetch.execution_time(),
            MIN_WAIT_BETWEEN_COMMANDS
        );
    }
}
