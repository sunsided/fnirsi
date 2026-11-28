//! The workbench file: which power supplies belong to a bench and how they are limited.
//!
//! The file is NOVA text, checked against the schema in `schema/workbench.novs`. Every
//! device is pinned by its USB serial number, so a name always means the same unit, no
//! matter which port it is plugged into or in which order the ports enumerate.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;

use crate::Result;

/// The schema every workbench file is checked against.
pub const SCHEMA: &str = include_str!("../schema/workbench.novs");

/// A parsed and checked workbench file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Bench {
    /// The devices of the bench, in file order. Never empty; names and serials are unique.
    pub devices: Vec<Entry>,
}

/// One device of the bench.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Entry {
    /// Name the device is addressed by.
    pub name: String,
    /// USB serial number the device is pinned to.
    pub serial: String,
    /// Expected content of the model register. `None` accepts any model.
    pub model: Option<String>,
    /// Operator limits. Absent limits do not restrict.
    #[serde(default)]
    pub limits: Limits,
    /// Setpoints for `bench apply`. Absent setpoints are left alone.
    #[serde(default)]
    pub setpoints: Setpoints,
}

/// Optional operator limits on the setpoints of one device.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[expect(
    clippy::struct_field_names,
    reason = "the field names are the keys of the workbench file"
)]
pub struct Limits {
    /// Highest voltage setpoint in volts.
    pub max_voltage: Option<f32>,
    /// Highest current setpoint in amperes.
    pub max_current: Option<f32>,
    /// Highest product of the setpoints in watts while the output is on.
    pub max_power: Option<f32>,
}

/// Optional setpoints to write to one device.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
pub struct Setpoints {
    /// Voltage setpoint in volts.
    pub voltage: Option<f32>,
    /// Current setpoint in amperes.
    pub current: Option<f32>,
}

impl Bench {
    /// Reads and checks the workbench file at `path`.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read or [`Bench::parse`] rejects it.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;

        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()).into())
    }

    /// Parses workbench text and checks it against the schema.
    ///
    /// # Errors
    ///
    /// Fails if the text is not valid NOVA, does not conform to the schema, or names a
    /// device or a serial number twice.
    pub fn parse(text: &str) -> Result<Self> {
        let schema = novafile::schema::parse_schema(SCHEMA)
            .map_err(|error| format!("built-in schema is broken: {error}"))?;
        let bench: Self = novafile::serde::from_str_with_schema(text, &schema)?;
        bench.check_unique()?;

        Ok(bench)
    }

    /// Returns the entry called `name`.
    ///
    /// # Errors
    ///
    /// Fails with the list of known names if there is no such entry.
    pub fn entry(&self, name: &str) -> Result<&Entry> {
        self.devices
            .iter()
            .find(|entry| entry.name == name)
            .ok_or_else(|| {
                let names: Vec<&str> = self.devices.iter().map(|e| e.name.as_str()).collect();
                format!(
                    "no device \"{name}\" in the bench; known: {}",
                    names.join(", ")
                )
                .into()
            })
    }

    /// Checks that no name and no serial number occurs twice.
    ///
    /// Two entries with one serial would make two names drive the same output.
    fn check_unique(&self) -> Result<()> {
        let mut names = HashSet::new();
        let mut serials = HashSet::new();

        for entry in &self.devices {
            if !names.insert(entry.name.as_str()) {
                return Err(format!("device name \"{}\" is used twice", entry.name).into());
            }

            if !serials.insert(entry.serial.as_str()) {
                return Err(format!("serial \"{}\" is used twice", entry.serial).into());
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example file shipped with the repository is valid.
    #[test]
    fn example_file_is_valid() {
        let bench = Bench::parse(include_str!("../../examples/workbench.nova")).expect("valid");

        assert_eq!(bench.devices.len(), 2);
        assert_eq!(bench.devices[0].name, "logic");
        assert_eq!(bench.devices[0].serial, "0123456789AB");
        assert_eq!(bench.devices[0].model.as_deref(), Some("IPS3608"));
        assert_eq!(bench.devices[0].limits.max_voltage, Some(5.5));
        assert_eq!(bench.devices[0].setpoints.current, Some(0.2));
        assert_eq!(bench.devices[1].limits.max_current, None);
        assert_eq!(bench.devices[1].setpoints, Setpoints::default());
    }

    /// Parses a bench with the given device lines and returns the error text.
    fn rejection(devices: &str) -> String {
        Bench::parse(&format!("devices:\n{devices}"))
            .expect_err("must be rejected")
            .to_string()
    }

    /// A device without a serial number is rejected: pinning is mandatory.
    #[test]
    fn serial_is_mandatory() {
        let error = rejection("  - name: a\n");

        assert!(error.contains("serial"), "{error}");
    }

    /// A serial made of digits must be quoted, otherwise it is a number.
    #[test]
    fn unquoted_numeric_serial_is_rejected() {
        let error = rejection("  - name: a\n    serial: 123456\n");

        assert!(error.contains("serial"), "{error}");
    }

    /// Names and serials must be unique.
    #[test]
    fn duplicates_are_rejected() {
        let same_name =
            rejection("  - name: a\n    serial: \"1\"\n  - name: a\n    serial: \"2\"\n");
        let same_serial =
            rejection("  - name: a\n    serial: \"1\"\n  - name: b\n    serial: \"1\"\n");

        assert!(same_name.contains('a'), "{same_name}");
        assert!(
            same_serial.contains("serial \"1\" is used twice"),
            "{same_serial}"
        );
    }

    /// Unknown fields, negative limits and an empty bench are rejected.
    #[test]
    fn schema_violations_are_rejected() {
        rejection("  - name: a\n    serial: \"1\"\n    colour: red\n");
        rejection("  - name: a\n    serial: \"1\"\n    limits:\n      max_voltage: -1.0\n");
        assert!(Bench::parse("devices: []\n").is_err());
    }

    /// Limits and setpoints may be written without a decimal point.
    #[test]
    fn integer_literals_are_numbers() {
        let text = "devices:\n  - name: a\n    serial: \"1\"\n    limits:\n      max_voltage: 24\n    setpoints:\n      voltage: 5\n";
        let bench = Bench::parse(text).expect("valid");

        assert_eq!(bench.devices[0].limits.max_voltage, Some(24.0));
        assert_eq!(bench.devices[0].setpoints.voltage, Some(5.0));
    }

    /// A document that names another schema is rejected.
    #[test]
    fn foreign_schema_reference_is_rejected() {
        let text = "@schema something-else@1.0.0\n\ndevices:\n  - name: a\n    serial: \"1\"\n";

        assert!(Bench::parse(text).is_err());
    }

    /// Lookup by name finds the entry or lists the known names.
    #[test]
    fn looks_up_entries_by_name() {
        let bench = Bench::parse(include_str!("../../examples/workbench.nova")).expect("valid");

        assert_eq!(bench.entry("motor").expect("exists").serial, "0A1B2C3D4E5F");
        assert!(
            bench
                .entry("nope")
                .expect_err("unknown")
                .to_string()
                .contains("logic, motor")
        );
    }
}
