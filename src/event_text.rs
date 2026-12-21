//! Plain-language text for IPMI System Event Log (SEL) records.
//!
//! Tables follow the public IPMI v2.0 specification:
//! * Table 42-1 — Event/Reading Type Code ranges,
//! * Table 42-2 — Generic Event/Reading Type Codes (threshold 0x01, discrete 0x02-0x0C),
//! * Table 42-3 — Sensor Type Codes and their sensor-specific offsets (event type 0x6F),
//!   including the Event Data 2 / Event Data 3 sub-fields where the spec defines them.
//!
//! The caller supplies the raw fields of a standard (type 0x02) SEL record:
//! sensor type (byte 11), event type (byte 13, low 7 bits), the event offset
//! (Event Data 1 low nibble), Event Data 2/3 and the event direction bit.
//! A data byte of 0xFF means "unspecified" in the spec and is ignored.

/// How alarming an event is, for colouring/filtering the event log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "Info",
            Severity::Warning => "Warning",
            Severity::Critical => "Critical",
        }
    }
}

/// Human name of an IPMI sensor type code (Table 42-3).
pub fn sensor_type_name(sensor_type: u8) -> &'static str {
    match sensor_type {
        0x00 => "Reserved",
        0x01 => "Temperature",
        0x02 => "Voltage",
        0x03 => "Current",
        0x04 => "Fan",
        0x05 => "Physical Security (Chassis Intrusion)",
        0x06 => "Platform Security Violation Attempt",
        0x07 => "Processor",
        0x08 => "Power Supply",
        0x09 => "Power Unit",
        0x0A => "Cooling Device",
        0x0B => "Other Units-based Sensor",
        0x0C => "Memory",
        0x0D => "Drive Slot (Bay)",
        0x0E => "POST Memory Resize",
        0x0F => "System Firmware Progress",
        0x10 => "Event Logging Disabled",
        0x11 => "Watchdog 1",
        0x12 => "System Event",
        0x13 => "Critical Interrupt",
        0x14 => "Button / Switch",
        0x15 => "Module / Board",
        0x16 => "Microcontroller / Coprocessor",
        0x17 => "Add-in Card",
        0x18 => "Chassis",
        0x19 => "Chip Set",
        0x1A => "Other FRU",
        0x1B => "Cable / Interconnect",
        0x1C => "Terminator",
        0x1D => "System Boot / Restart Initiated",
        0x1E => "Boot Error",
        0x1F => "Base OS Boot / Installation Status",
        0x20 => "OS Stop / Shutdown",
        0x21 => "Slot / Connector",
        0x22 => "System ACPI Power State",
        0x23 => "Watchdog 2",
        0x24 => "Platform Alert",
        0x25 => "Entity Presence",
        0x26 => "Monitor ASIC / IC",
        0x27 => "LAN",
        0x28 => "Management Subsystem Health",
        0x29 => "Battery",
        0x2A => "Session Audit",
        0x2B => "Version Change",
        0x2C => "FRU State",
        0x2D..=0xBF => "Reserved",
        0xC0..=0xFF => "OEM",
    }
}

/// "Assertion" / "Deassertion", as shown in IPMIView's direction column.
pub fn direction(deasserted: bool) -> &'static str {
    if deasserted {
        "Deassertion"
    } else {
        "Assertion"
    }
}

/// Describe one SEL event in plain language (direction not included; see [`direction`]).
pub fn describe(
    sensor_type: u8,
    event_type: u8,
    offset: u8,
    data2: u8,
    data3: u8,
    deasserted: bool,
) -> String {
    // Direction is reported separately by the caller; kept in the signature so
    // future wording can depend on it without an API change.
    let _ = deasserted;
    let event_type = event_type & 0x7F;
    let offset = offset & 0x0F;
    match event_type {
        0x01 => threshold_text(offset)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Threshold offset 0x{offset:02X}")),
        0x02..=0x0C => generic_text(event_type, offset)
            .map(str::to_string)
            .unwrap_or_else(|| format!("Event type 0x{event_type:02X}, offset 0x{offset:02X}")),
        0x6F => {
            if sensor_type >= 0xC0 {
                return oem_text(offset, data2, data3);
            }
            match specific_text(sensor_type, offset) {
                Some(base) => match specific_detail(sensor_type, offset, data2, data3) {
                    Some(detail) => format!("{base} ({detail})"),
                    None => base.to_string(),
                },
                None => format!("Sensor-specific offset 0x{offset:02X}"),
            }
        }
        0x70..=0x7F => oem_text(offset, data2, data3),
        _ => format!("Event type 0x{event_type:02X}, offset 0x{offset:02X}"),
    }
}

/// Severity of an event (independent of direction; a deassertion of a
/// critical state is still reported with the state's severity).
pub fn severity(sensor_type: u8, event_type: u8, offset: u8) -> Severity {
    use Severity::*;
    let event_type = event_type & 0x7F;
    let offset = offset & 0x0F;
    match event_type {
        0x01 => match offset {
            0x00 | 0x01 | 0x06 | 0x07 => Warning,
            0x02..=0x05 | 0x08..=0x0B => Critical,
            _ => Info,
        },
        0x04 | 0x05 | 0x06 => {
            if offset == 0x01 {
                Warning
            } else {
                Info
            }
        }
        0x07 => match offset {
            0x01 | 0x04 => Warning,
            0x02 | 0x03 | 0x05 | 0x06 => Critical,
            _ => Info,
        },
        0x09 => {
            if offset == 0x00 {
                Warning
            } else {
                Info
            }
        }
        0x0A => match offset {
            0x04..=0x06 => Warning,
            0x08 => Critical,
            _ => Info,
        },
        0x0B => match offset {
            0x01 | 0x05 => Critical,
            0x02..=0x04 | 0x06 | 0x07 => Warning,
            _ => Info,
        },
        0x6F if sensor_type < 0xC0 => specific_severity(sensor_type, offset),
        _ => Info,
    }
}

// ---------------------------------------------------------------------------
// Table 42-2: threshold and generic discrete states
// ---------------------------------------------------------------------------

fn threshold_text(offset: u8) -> Option<&'static str> {
    Some(match offset {
        0x00 => "Lower Non-critical going low",
        0x01 => "Lower Non-critical going high",
        0x02 => "Lower Critical going low",
        0x03 => "Lower Critical going high",
        0x04 => "Lower Non-recoverable going low",
        0x05 => "Lower Non-recoverable going high",
        0x06 => "Upper Non-critical going low",
        0x07 => "Upper Non-critical going high",
        0x08 => "Upper Critical going low",
        0x09 => "Upper Critical going high",
        0x0A => "Upper Non-recoverable going low",
        0x0B => "Upper Non-recoverable going high",
        _ => return None,
    })
}

fn generic_text(event_type: u8, offset: u8) -> Option<&'static str> {
    Some(match (event_type, offset) {
        // DMI usage state
        (0x02, 0x00) => "Transition to Idle",
        (0x02, 0x01) => "Transition to Active",
        (0x02, 0x02) => "Transition to Busy",
        // Digital discrete
        (0x03, 0x00) => "State Deasserted",
        (0x03, 0x01) => "State Asserted",
        (0x04, 0x00) => "Predictive Failure deasserted",
        (0x04, 0x01) => "Predictive Failure asserted",
        (0x05, 0x00) => "Limit Not Exceeded",
        (0x05, 0x01) => "Limit Exceeded",
        (0x06, 0x00) => "Performance Met",
        (0x06, 0x01) => "Performance Lags",
        // Severity
        (0x07, 0x00) => "Transition to OK",
        (0x07, 0x01) => "Transition to Non-Critical from OK",
        (0x07, 0x02) => "Transition to Critical from less severe",
        (0x07, 0x03) => "Transition to Non-recoverable from less severe",
        (0x07, 0x04) => "Transition to Non-Critical from more severe",
        (0x07, 0x05) => "Transition to Critical from Non-recoverable",
        (0x07, 0x06) => "Transition to Non-recoverable",
        (0x07, 0x07) => "Monitor",
        (0x07, 0x08) => "Informational",
        // Availability
        (0x08, 0x00) => "Device Removed / Device Absent",
        (0x08, 0x01) => "Device Inserted / Device Present",
        (0x09, 0x00) => "Device Disabled",
        (0x09, 0x01) => "Device Enabled",
        (0x0A, 0x00) => "Transition to Running",
        (0x0A, 0x01) => "Transition to In Test",
        (0x0A, 0x02) => "Transition to Power Off",
        (0x0A, 0x03) => "Transition to On Line",
        (0x0A, 0x04) => "Transition to Off Line",
        (0x0A, 0x05) => "Transition to Off Duty",
        (0x0A, 0x06) => "Transition to Degraded",
        (0x0A, 0x07) => "Transition to Power Save",
        (0x0A, 0x08) => "Install Error",
        // Redundancy
        (0x0B, 0x00) => "Fully Redundant",
        (0x0B, 0x01) => "Redundancy Lost",
        (0x0B, 0x02) => "Redundancy Degraded",
        (0x0B, 0x03) => "Non-redundant: Sufficient Resources from Redundant",
        (0x0B, 0x04) => "Non-redundant: Sufficient Resources from Insufficient Resources",
        (0x0B, 0x05) => "Non-redundant: Insufficient Resources",
        (0x0B, 0x06) => "Redundancy Degraded from Fully Redundant",
        (0x0B, 0x07) => "Redundancy Degraded from Non-redundant",
        // ACPI device power
        (0x0C, 0x00) => "D0 Power State",
        (0x0C, 0x01) => "D1 Power State",
        (0x0C, 0x02) => "D2 Power State",
        (0x0C, 0x03) => "D3 Power State",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Table 42-3: sensor-specific offsets (event type 0x6F)
// ---------------------------------------------------------------------------

fn specific_text(sensor_type: u8, offset: u8) -> Option<&'static str> {
    Some(match (sensor_type, offset) {
        // Physical Security
        (0x05, 0x00) => "General Chassis Intrusion",
        (0x05, 0x01) => "Drive Bay intrusion",
        (0x05, 0x02) => "I/O Card area intrusion",
        (0x05, 0x03) => "Processor area intrusion",
        (0x05, 0x04) => "LAN Leash Lost (system unplugged from LAN)",
        (0x05, 0x05) => "Unauthorized dock",
        (0x05, 0x06) => "FAN area intrusion",
        // Platform Security Violation Attempt
        (0x06, 0x00) => "Secure Mode (Front Panel Lockout) Violation attempt",
        (0x06, 0x01) => "Pre-boot Password Violation - user password",
        (0x06, 0x02) => "Pre-boot Password Violation - setup password",
        (0x06, 0x03) => "Pre-boot Password Violation - network boot password",
        (0x06, 0x04) => "Other pre-boot Password Violation",
        (0x06, 0x05) => "Out-of-band Access Password Violation",
        // Processor
        (0x07, 0x00) => "IERR",
        (0x07, 0x01) => "Thermal Trip",
        (0x07, 0x02) => "FRB1/BIST failure",
        (0x07, 0x03) => "FRB2/Hang in POST failure",
        (0x07, 0x04) => "FRB3/Processor Startup/Initialization failure",
        (0x07, 0x05) => "Configuration Error",
        (0x07, 0x06) => "SM BIOS Uncorrectable CPU-complex Error",
        (0x07, 0x07) => "Processor Presence detected",
        (0x07, 0x08) => "Processor disabled",
        (0x07, 0x09) => "Terminator Presence Detected",
        (0x07, 0x0A) => "Processor Automatically Throttled",
        (0x07, 0x0B) => "Machine Check Exception (Uncorrectable)",
        (0x07, 0x0C) => "Correctable Machine Check Error",
        // Power Supply
        (0x08, 0x00) => "Presence detected",
        (0x08, 0x01) => "Power Supply Failure detected",
        (0x08, 0x02) => "Predictive Failure",
        (0x08, 0x03) => "Power Supply input lost (AC/DC)",
        (0x08, 0x04) => "Power Supply input lost or out-of-range",
        (0x08, 0x05) => "Power Supply input out-of-range, but present",
        (0x08, 0x06) => "Configuration error",
        (0x08, 0x07) => "Power Supply Inactive (standby state)",
        // Power Unit
        (0x09, 0x00) => "Power Off / Power Down",
        (0x09, 0x01) => "Power Cycle",
        (0x09, 0x02) => "240VA Power Down",
        (0x09, 0x03) => "Interlock Power Down",
        (0x09, 0x04) => "AC lost / Power input lost",
        (0x09, 0x05) => "Soft Power Control Failure",
        (0x09, 0x06) => "Power Unit Failure detected",
        (0x09, 0x07) => "Predictive Failure",
        // Memory
        (0x0C, 0x00) => "Correctable ECC",
        (0x0C, 0x01) => "Uncorrectable ECC",
        (0x0C, 0x02) => "Parity",
        (0x0C, 0x03) => "Memory Scrub Failed",
        (0x0C, 0x04) => "Memory Device Disabled",
        (0x0C, 0x05) => "Correctable ECC logging limit reached",
        (0x0C, 0x06) => "Presence detected",
        (0x0C, 0x07) => "Configuration error",
        (0x0C, 0x08) => "Spare",
        (0x0C, 0x09) => "Memory Automatically Throttled",
        (0x0C, 0x0A) => "Critical Overtemperature",
        // Drive Slot
        (0x0D, 0x00) => "Drive Presence",
        (0x0D, 0x01) => "Drive Fault",
        (0x0D, 0x02) => "Predictive Failure",
        (0x0D, 0x03) => "Hot Spare",
        (0x0D, 0x04) => "Consistency Check / Parity Check in progress",
        (0x0D, 0x05) => "In Critical Array",
        (0x0D, 0x06) => "In Failed Array",
        (0x0D, 0x07) => "Rebuild/Remap in progress",
        (0x0D, 0x08) => "Rebuild/Remap Aborted",
        // System Firmware Progress
        (0x0F, 0x00) => "System Firmware Error (POST Error)",
        (0x0F, 0x01) => "System Firmware Hang",
        (0x0F, 0x02) => "System Firmware Progress",
        // Event Logging Disabled
        (0x10, 0x00) => "Correctable Memory Error Logging Disabled",
        (0x10, 0x01) => "Event Type Logging Disabled",
        (0x10, 0x02) => "Log Area Reset/Cleared",
        (0x10, 0x03) => "All Event Logging Disabled",
        (0x10, 0x04) => "SEL Full",
        (0x10, 0x05) => "SEL Almost Full",
        (0x10, 0x06) => "Correctable Machine Check Error Logging Disabled",
        // Watchdog 1
        (0x11, 0x00) => "BIOS Watchdog Reset",
        (0x11, 0x01) => "OS Watchdog Reset",
        (0x11, 0x02) => "OS Watchdog Shut Down",
        (0x11, 0x03) => "OS Watchdog Power Down",
        (0x11, 0x04) => "OS Watchdog Power Cycle",
        (0x11, 0x05) => "OS Watchdog NMI / Diagnostic Interrupt",
        (0x11, 0x06) => "OS Watchdog Expired, status only",
        (0x11, 0x07) => "OS Watchdog pre-timeout Interrupt, non-NMI",
        // System Event
        (0x12, 0x00) => "System Reconfigured",
        (0x12, 0x01) => "OEM System Boot Event",
        (0x12, 0x02) => "Undetermined system hardware failure",
        (0x12, 0x03) => "Entry added to Auxiliary Log",
        (0x12, 0x04) => "PEF Action",
        (0x12, 0x05) => "Timestamp Clock Synch",
        // Critical Interrupt
        (0x13, 0x00) => "Front Panel NMI / Diagnostic Interrupt",
        (0x13, 0x01) => "Bus Timeout",
        (0x13, 0x02) => "I/O channel check NMI",
        (0x13, 0x03) => "Software NMI",
        (0x13, 0x04) => "PCI PERR",
        (0x13, 0x05) => "PCI SERR",
        (0x13, 0x06) => "EISA Fail Safe Timeout",
        (0x13, 0x07) => "Bus Correctable Error",
        (0x13, 0x08) => "Bus Uncorrectable Error",
        (0x13, 0x09) => "Fatal NMI",
        (0x13, 0x0A) => "Bus Fatal Error",
        (0x13, 0x0B) => "Bus Degraded",
        // Button / Switch
        (0x14, 0x00) => "Power Button pressed",
        (0x14, 0x01) => "Sleep Button pressed",
        (0x14, 0x02) => "Reset Button pressed",
        (0x14, 0x03) => "FRU latch open",
        (0x14, 0x04) => "FRU service request button",
        // Chip Set
        (0x19, 0x00) => "Soft Power Control Failure",
        (0x19, 0x01) => "Thermal Trip",
        // Cable / Interconnect
        (0x1B, 0x00) => "Cable/Interconnect is connected",
        (0x1B, 0x01) => "Configuration Error - Incorrect cable connected / Incorrect interconnection",
        // System Boot / Restart Initiated
        (0x1D, 0x00) => "Initiated by power up",
        (0x1D, 0x01) => "Initiated by hard reset",
        (0x1D, 0x02) => "Initiated by warm reset",
        (0x1D, 0x03) => "User requested PXE boot",
        (0x1D, 0x04) => "Automatic boot to diagnostic",
        (0x1D, 0x05) => "OS / run-time software initiated hard reset",
        (0x1D, 0x06) => "OS / run-time software initiated warm reset",
        (0x1D, 0x07) => "System Restart",
        // Boot Error
        (0x1E, 0x00) => "No bootable media",
        (0x1E, 0x01) => "Non-bootable diskette left in drive",
        (0x1E, 0x02) => "PXE Server not found",
        (0x1E, 0x03) => "Invalid boot sector",
        (0x1E, 0x04) => "Timeout waiting for user selection of boot source",
        // Base OS Boot / Installation Status
        (0x1F, 0x00) => "A: boot completed",
        (0x1F, 0x01) => "C: boot completed",
        (0x1F, 0x02) => "PXE boot completed",
        (0x1F, 0x03) => "Diagnostic boot completed",
        (0x1F, 0x04) => "CD-ROM boot completed",
        (0x1F, 0x05) => "ROM boot completed",
        (0x1F, 0x06) => "Boot completed - boot device not specified",
        (0x1F, 0x07) => "Base OS/Hypervisor Installation started",
        (0x1F, 0x08) => "Base OS/Hypervisor Installation completed",
        (0x1F, 0x09) => "Base OS/Hypervisor Installation aborted",
        (0x1F, 0x0A) => "Base OS/Hypervisor Installation failed",
        // OS Stop / Shutdown
        (0x20, 0x00) => "Critical stop during OS load / initialization",
        (0x20, 0x01) => "Run-time Critical Stop",
        (0x20, 0x02) => "OS Graceful Stop",
        (0x20, 0x03) => "OS Graceful Shutdown",
        (0x20, 0x04) => "Soft Shutdown initiated by PEF",
        (0x20, 0x05) => "Agent Not Responding",
        // Slot / Connector
        (0x21, 0x00) => "Fault Status asserted",
        (0x21, 0x01) => "Identify Status asserted",
        (0x21, 0x02) => "Slot / Connector Device installed/attached",
        (0x21, 0x03) => "Slot / Connector Ready for Device Installation",
        (0x21, 0x04) => "Slot / Connector Ready for Device Removal",
        (0x21, 0x05) => "Slot Power is Off",
        (0x21, 0x06) => "Slot / Connector Device Removal Request",
        (0x21, 0x07) => "Interlock asserted",
        (0x21, 0x08) => "Slot is Disabled",
        (0x21, 0x09) => "Slot holds spare device",
        // System ACPI Power State
        (0x22, 0x00) => "S0 / G0 \"working\"",
        (0x22, 0x01) => "S1 \"sleeping with system h/w & processor context maintained\"",
        (0x22, 0x02) => "S2 \"sleeping, processor context lost\"",
        (0x22, 0x03) => "S3 \"sleeping, processor & h/w context lost, memory retained\"",
        (0x22, 0x04) => "S4 \"non-volatile sleep / suspend-to-disk\"",
        (0x22, 0x05) => "S5 / G2 \"soft-off\"",
        (0x22, 0x06) => "S4 / S5 soft-off, particular S4/S5 state cannot be determined",
        (0x22, 0x07) => "G3 / Mechanical Off",
        (0x22, 0x08) => "Sleeping in an S1, S2, or S3 state",
        (0x22, 0x09) => "G1 sleeping",
        (0x22, 0x0A) => "S5 entered by override",
        (0x22, 0x0B) => "Legacy ON state",
        (0x22, 0x0C) => "Legacy OFF state",
        (0x22, 0x0E) => "Unknown",
        // Watchdog 2
        (0x23, 0x00) => "Timer expired, status only",
        (0x23, 0x01) => "Hard Reset",
        (0x23, 0x02) => "Power Down",
        (0x23, 0x03) => "Power Cycle",
        (0x23, 0x08) => "Timer interrupt",
        // Platform Alert
        (0x24, 0x00) => "Platform generated page",
        (0x24, 0x01) => "Platform generated LAN alert",
        (0x24, 0x02) => "Platform Event Trap generated",
        (0x24, 0x03) => "Platform generated SNMP trap, OEM format",
        // Entity Presence
        (0x25, 0x00) => "Entity Present",
        (0x25, 0x01) => "Entity Absent",
        (0x25, 0x02) => "Entity Disabled",
        // LAN
        (0x27, 0x00) => "LAN Heartbeat Lost",
        (0x27, 0x01) => "LAN Heartbeat",
        // Management Subsystem Health
        (0x28, 0x00) => "Sensor access degraded or unavailable",
        (0x28, 0x01) => "Controller access degraded or unavailable",
        (0x28, 0x02) => "Management controller off-line",
        (0x28, 0x03) => "Management controller unavailable",
        (0x28, 0x04) => "Sensor failure",
        (0x28, 0x05) => "FRU failure",
        // Battery
        (0x29, 0x00) => "Battery low (predictive failure)",
        (0x29, 0x01) => "Battery failed",
        (0x29, 0x02) => "Battery presence detected",
        // Session Audit
        (0x2A, 0x00) => "Session Activated",
        (0x2A, 0x01) => "Session Deactivated",
        (0x2A, 0x02) => "Invalid Username or Password",
        (0x2A, 0x03) => "Invalid password disable",
        // Version Change
        (0x2B, 0x00) => "Hardware change detected with associated Entity",
        (0x2B, 0x01) => "Firmware or software change detected with associated Entity",
        (0x2B, 0x02) => "Hardware incompatibility detected with associated Entity",
        (0x2B, 0x03) => "Firmware or software incompatibility detected with associated Entity",
        (0x2B, 0x04) => "Entity is of an invalid or unsupported hardware version",
        (0x2B, 0x05) => "Entity contains an invalid or unsupported firmware or software version",
        (0x2B, 0x06) => "Hardware Change detected with associated Entity was successful",
        (0x2B, 0x07) => "Software or F/W Change detected with associated Entity was successful",
        // FRU State
        (0x2C, 0x00) => "FRU Not Installed",
        (0x2C, 0x01) => "FRU Inactive",
        (0x2C, 0x02) => "FRU Activation Requested",
        (0x2C, 0x03) => "FRU Activation In Progress",
        (0x2C, 0x04) => "FRU Active",
        (0x2C, 0x05) => "FRU Deactivation Requested",
        (0x2C, 0x06) => "FRU Deactivation In Progress",
        (0x2C, 0x07) => "FRU Communication Lost",
        _ => return None,
    })
}

/// Extra detail decoded from Event Data 2/3 where Table 42-3 defines it.
fn specific_detail(sensor_type: u8, offset: u8, d2: u8, d3: u8) -> Option<String> {
    let have2 = d2 != 0xFF;
    let have3 = d3 != 0xFF;
    match (sensor_type, offset) {
        (0x05, 0x04) if have2 => Some(format!("network controller #{d2}")),
        (0x08, 0x06) if have3 => Some(
            match d3 & 0x0F {
                0x00 => "Vendor mismatch",
                0x01 => "Revision mismatch",
                0x02 => "Processor missing",
                0x03 => "Power Supply rating mismatch",
                0x04 => "Voltage rating mismatch",
                _ => "unknown error type",
            }
            .to_string(),
        ),
        (0x0C, 0x00..=0x05) | (0x0C, 0x08..=0x0A) if have3 => {
            Some(format!("memory module/device 0x{d3:02X}"))
        }
        (0x0F, 0x00) if have2 => Some(firmware_error(d2)),
        (0x0F, 0x01) | (0x0F, 0x02) if have2 => Some(firmware_progress(d2)),
        (0x10, 0x00) if have2 => Some(format!("memory module/device 0x{d2:02X}")),
        (0x10, 0x01) if have2 => {
            let mut s = format!("event/reading type 0x{d2:02X}");
            if have3 {
                if d3 & 0x20 != 0 {
                    s.push_str(", all events of this type");
                } else {
                    let dir = if d3 & 0x10 != 0 { "assertion" } else { "deassertion" };
                    s.push_str(&format!(", {dir} offset 0x{:02X}", d3 & 0x0F));
                }
            }
            Some(s)
        }
        (0x10, 0x05) if have3 => Some(format!("{d3}% full")),
        (0x10, 0x06) if have2 => {
            let mut s = format!("entity instance {d2}");
            if have3 {
                s.push_str(&format!(", processor 0x{d3:02X}"));
            }
            Some(s)
        }
        (0x12, 0x03) if have2 => {
            let action = match d2 >> 4 {
                0x0 => "entry added",
                0x1 => "entry added (no standard IPMI event mapping)",
                0x2 => "entry added with corresponding SEL entries",
                0x3 => "log cleared",
                0x4 => "log disabled",
                0x5 => "log enabled",
                _ => "unknown action",
            };
            let log = match d2 & 0x0F {
                0x0 => "MCA log",
                0x1 => "OEM log 1",
                0x2 => "OEM log 2",
                _ => "unknown log",
            };
            Some(format!("{log}: {action}"))
        }
        (0x12, 0x04) if have2 => {
            const ACTIONS: [(u8, &str); 6] = [
                (0x01, "Alert"),
                (0x02, "Power off"),
                (0x04, "Reset"),
                (0x08, "Power cycle"),
                (0x10, "OEM action"),
                (0x20, "Diagnostic interrupt (NMI)"),
            ];
            let names: Vec<&str> = ACTIONS
                .iter()
                .filter(|(bit, _)| d2 & bit != 0)
                .map(|(_, n)| *n)
                .collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(", "))
            }
        }
        (0x12, 0x05) if have2 => {
            let clock = if d2 & 0x0F == 0x01 { "SDR" } else { "SEL" };
            let which = if d2 & 0x80 != 0 { "second" } else { "first" };
            Some(format!("{clock} timestamp clock updated, {which} of pair"))
        }
        (0x1D, 0x07) if have2 => {
            let cause = match d2 & 0x0F {
                0x0 => "unknown",
                0x1 => "Chassis Control command",
                0x2 => "reset via pushbutton",
                0x3 => "power-up via power pushbutton",
                0x4 => "watchdog expiration",
                0x5 => "OEM",
                0x6 => "power restore policy: always restore",
                0x7 => "power restore policy: restore previous state",
                0x8 => "reset via PEF",
                0x9 => "power-cycle via PEF",
                0xA => "soft reset",
                0xB => "power-up via RTC wakeup",
                _ => "reserved",
            };
            let mut s = format!("cause: {cause}");
            if have3 {
                s.push_str(&format!(", channel {}", d3 & 0x0F));
            }
            Some(s)
        }
        (0x21, _) if have2 || have3 => {
            let mut parts = Vec::new();
            if have2 {
                let kind = match d2 & 0x7F {
                    0x00 => "PCI",
                    0x01 => "Drive Array",
                    0x02 => "External Peripheral Connector",
                    0x03 => "Docking",
                    0x04 => "Other standard internal expansion slot",
                    0x05 => "Slot associated with entity",
                    0x06 => "AdvancedTCA",
                    0x07 => "DIMM/memory device",
                    0x08 => "FAN",
                    0x09 => "PCI Express",
                    0x0A => "SCSI (parallel)",
                    0x0B => "SATA / SAS",
                    _ => "other slot type",
                };
                parts.push(kind.to_string());
            }
            if have3 {
                parts.push(format!("slot {d3}"));
            }
            Some(parts.join(", "))
        }
        (0x23, _) if have2 => {
            let intr = match d2 >> 4 {
                0x0 => "no interrupt",
                0x1 => "SMI",
                0x2 => "NMI",
                0x3 => "messaging interrupt",
                0xF => "unspecified interrupt",
                _ => "reserved interrupt",
            };
            let timer = match d2 & 0x0F {
                0x1 => "BIOS FRB2",
                0x2 => "BIOS/POST",
                0x3 => "OS Load",
                0x4 => "SMS/OS",
                0x5 => "OEM",
                0xF => "unspecified",
                _ => "reserved",
            };
            Some(format!("timer use: {timer}, interrupt: {intr}"))
        }
        (0x28, 0x04) if have2 => Some(format!("sensor #0x{d2:02X}")),
        (0x28, 0x05) if have2 => Some(format!("FRU device 0x{d2:02X}")),
        (0x2A, _) if have2 || have3 => {
            let mut parts = Vec::new();
            if have2 {
                parts.push(format!("user ID {}", d2 & 0x3F));
            }
            if have3 {
                parts.push(format!("channel {}", d3 & 0x0F));
                if offset == 0x01 {
                    let why = match (d3 >> 4) & 0x03 {
                        0 => "Close Session command",
                        1 => "timeout",
                        2 => "LAN/serial connection closed",
                        _ => "unknown cause",
                    };
                    parts.push(format!("by {why}"));
                }
            }
            Some(parts.join(", "))
        }
        (0x2B, _) if have2 => version_change(d2).map(str::to_string),
        (0x2C, _) if have2 => {
            let cause = match d2 >> 4 {
                0x0 => "normal state change",
                0x1 => "commanded by external software",
                0x2 => "operator changed handle latch",
                0x3 => "operator pressed hot swap push button",
                0x4 => "FRU programmatic action",
                0x5 => "communication lost",
                0x6 => "communication lost due to local failure",
                0x7 => "unexpected extraction",
                0x8 => "operator intervention/update",
                0x9 => "unable to compute IPMB address",
                0xA => "unexpected deactivation",
                0xF => "cause unknown",
                _ => "reserved cause",
            };
            Some(format!("{cause}, previous state M{}", d2 & 0x0F))
        }
        _ => None,
    }
}

fn firmware_error(code: u8) -> String {
    let s = match code {
        0x00 => "Unspecified",
        0x01 => "No system memory is physically installed",
        0x02 => "No usable system memory",
        0x03 => "Unrecoverable hard-disk/ATAPI/IDE device failure",
        0x04 => "Unrecoverable system-board failure",
        0x05 => "Unrecoverable diskette subsystem failure",
        0x06 => "Unrecoverable hard-disk controller failure",
        0x07 => "Unrecoverable PS/2 or USB keyboard failure",
        0x08 => "Removable boot media not found",
        0x09 => "Unrecoverable video controller failure",
        0x0A => "No video device detected",
        0x0B => "Firmware (BIOS) ROM corruption detected",
        0x0C => "CPU voltage mismatch",
        0x0D => "CPU speed matching failure",
        _ => return format!("error code 0x{code:02X}"),
    };
    s.to_string()
}

fn firmware_progress(code: u8) -> String {
    let s = match code {
        0x00 => "Unspecified",
        0x01 => "Memory initialization",
        0x02 => "Hard-disk initialization",
        0x03 => "Secondary processor(s) initialization",
        0x04 => "User authentication",
        0x05 => "User-initiated system setup",
        0x06 => "USB resource configuration",
        0x07 => "PCI resource configuration",
        0x08 => "Option ROM initialization",
        0x09 => "Video initialization",
        0x0A => "Cache initialization",
        0x0B => "SM Bus initialization",
        0x0C => "Keyboard controller initialization",
        0x0D => "Embedded controller/management controller initialization",
        0x0E => "Docking station attachment",
        0x0F => "Enabling docking station",
        0x10 => "Docking station ejection",
        0x11 => "Disabling docking station",
        0x12 => "Calling operating system wake-up vector",
        0x13 => "Starting operating system boot process",
        0x14 => "Baseboard or motherboard initialization",
        0x16 => "Floppy initialization",
        0x17 => "Keyboard test",
        0x18 => "Pointing device test",
        0x19 => "Primary processor initialization",
        _ => return format!("progress code 0x{code:02X}"),
    };
    s.to_string()
}

fn version_change(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => return None, // unspecified
        0x01 => "management controller device ID",
        0x02 => "management controller firmware revision",
        0x03 => "management controller device revision",
        0x04 => "management controller manufacturer ID",
        0x05 => "management controller IPMI version",
        0x06 => "management controller auxiliary firmware ID",
        0x07 => "management controller firmware boot block",
        0x08 => "other management controller firmware",
        0x09 => "system firmware (EFI / BIOS) change",
        0x0A => "SMBIOS change",
        0x0B => "operating system change",
        0x0C => "operating system loader change",
        0x0D => "service or diagnostic partition change",
        0x0E => "management software agent change",
        0x0F => "management software application change",
        0x10 => "management software middleware change",
        0x11 => "programmable hardware change (e.g. FPGA)",
        0x12 => "board/FRU module change",
        0x13 => "board/FRU component change",
        0x14 => "board/FRU replaced with equivalent version",
        0x15 => "board/FRU replaced with newer version",
        0x16 => "board/FRU replaced with older version",
        0x17 => "board/FRU hardware configuration change",
        _ => return None,
    })
}

fn oem_text(offset: u8, d2: u8, d3: u8) -> String {
    let mut s = format!("OEM event 0x{offset:02X}");
    if d2 != 0xFF || d3 != 0xFF {
        s.push_str(&format!(" (data 0x{d2:02X} 0x{d3:02X})"));
    }
    s
}

fn specific_severity(sensor_type: u8, offset: u8) -> Severity {
    use Severity::*;
    match (sensor_type, offset) {
        (0x05, _) | (0x06, _) => Warning,
        // Processor
        (0x07, 0x00..=0x06) | (0x07, 0x0B) => Critical,
        (0x07, 0x08) | (0x07, 0x0A) | (0x07, 0x0C) => Warning,
        // Power Supply
        (0x08, 0x01) | (0x08, 0x03) | (0x08, 0x04) => Critical,
        (0x08, 0x02) | (0x08, 0x05) | (0x08, 0x06) | (0x08, 0x07) => Warning,
        // Power Unit
        (0x09, 0x02) | (0x09, 0x04) | (0x09, 0x05) | (0x09, 0x06) => Critical,
        (0x09, 0x03) | (0x09, 0x07) => Warning,
        // Memory
        (0x0C, 0x01) | (0x0C, 0x02) | (0x0C, 0x03) | (0x0C, 0x07) | (0x0C, 0x0A) => Critical,
        (0x0C, 0x00) | (0x0C, 0x04) | (0x0C, 0x05) | (0x0C, 0x09) => Warning,
        // Drive Slot
        (0x0D, 0x01) | (0x0D, 0x05) | (0x0D, 0x06) => Critical,
        (0x0D, 0x02) | (0x0D, 0x08) => Warning,
        // System Firmware Progress
        (0x0F, 0x00) | (0x0F, 0x01) => Critical,
        // Event Logging Disabled
        (0x10, 0x02) => Info,
        (0x10, _) => Warning,
        // Watchdog 1
        (0x11, _) => Warning,
        // System Event
        (0x12, 0x02) => Critical,
        // Critical Interrupt
        (0x13, 0x00) | (0x13, 0x03) | (0x13, 0x07) | (0x13, 0x0B) => Warning,
        (0x13, _) => Critical,
        // Chip Set
        (0x19, 0x00) | (0x19, 0x01) => Critical,
        (0x1B, 0x01) => Warning,
        (0x1E, _) => Warning,
        (0x1F, 0x09) | (0x1F, 0x0A) => Warning,
        // OS Stop / Shutdown
        (0x20, 0x00) | (0x20, 0x01) => Critical,
        (0x20, 0x05) => Warning,
        (0x21, 0x00) => Warning,
        // Watchdog 2
        (0x23, 0x00..=0x03) | (0x23, 0x08) => Warning,
        (0x25, 0x02) => Warning,
        (0x27, 0x00) => Warning,
        (0x28, 0x00..=0x05) => Warning,
        // Battery
        (0x29, 0x00) => Warning,
        (0x29, 0x01) => Critical,
        (0x2A, 0x02) | (0x2A, 0x03) => Warning,
        (0x2B, 0x02..=0x05) => Warning,
        (0x2C, 0x07) => Warning,
        _ => Info,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_type_names() {
        assert_eq!(sensor_type_name(0x01), "Temperature");
        assert_eq!(sensor_type_name(0x05), "Physical Security (Chassis Intrusion)");
        assert_eq!(sensor_type_name(0x0F), "System Firmware Progress");
        assert_eq!(sensor_type_name(0x1D), "System Boot / Restart Initiated");
        assert_eq!(sensor_type_name(0x23), "Watchdog 2");
        assert_eq!(sensor_type_name(0x2C), "FRU State");
        assert_eq!(sensor_type_name(0x2D), "Reserved");
        assert_eq!(sensor_type_name(0xC0), "OEM");
        assert_eq!(sensor_type_name(0xFF), "OEM");
    }

    #[test]
    fn direction_words() {
        assert_eq!(direction(false), "Assertion");
        assert_eq!(direction(true), "Deassertion");
    }

    #[test]
    fn threshold_events() {
        assert_eq!(describe(0x01, 0x01, 0x09, 0x50, 0x4B, false), "Upper Critical going high");
        assert_eq!(describe(0x04, 0x01, 0x00, 0xFF, 0xFF, true), "Lower Non-critical going low");
        assert_eq!(describe(0x02, 0x01, 0x0B, 0, 0, false), "Upper Non-recoverable going high");
        assert_eq!(severity(0x01, 0x01, 0x07), Severity::Warning);
        assert_eq!(severity(0x04, 0x01, 0x02), Severity::Critical);
        assert_eq!(severity(0x02, 0x01, 0x0A), Severity::Critical);
        // Direction bit set in raw event type byte is ignored.
        assert_eq!(describe(0x01, 0x81, 0x09, 0, 0, true), "Upper Critical going high");
    }

    #[test]
    fn generic_discrete() {
        assert_eq!(describe(0x08, 0x0B, 0x01, 0xFF, 0xFF, false), "Redundancy Lost");
        assert_eq!(severity(0x08, 0x0B, 0x01), Severity::Critical);
        assert_eq!(describe(0x07, 0x03, 0x01, 0xFF, 0xFF, false), "State Asserted");
        assert_eq!(describe(0x0D, 0x08, 0x01, 0xFF, 0xFF, false), "Device Inserted / Device Present");
        assert_eq!(severity(0x0D, 0x08, 0x01), Severity::Info);
        assert_eq!(severity(0x01, 0x07, 0x02), Severity::Critical);
    }

    #[test]
    fn power_supply() {
        assert_eq!(describe(0x08, 0x6F, 0x00, 0xFF, 0xFF, false), "Presence detected");
        assert_eq!(describe(0x08, 0x6F, 0x01, 0xFF, 0xFF, false), "Power Supply Failure detected");
        assert_eq!(describe(0x08, 0x6F, 0x03, 0xFF, 0xFF, false), "Power Supply input lost (AC/DC)");
        assert_eq!(
            describe(0x08, 0x6F, 0x06, 0xFF, 0x03, false),
            "Configuration error (Power Supply rating mismatch)"
        );
        assert_eq!(severity(0x08, 0x6F, 0x00), Severity::Info);
        assert_eq!(severity(0x08, 0x6F, 0x01), Severity::Critical);
        assert_eq!(severity(0x08, 0x6F, 0x03), Severity::Critical);
    }

    #[test]
    fn memory_and_processor() {
        assert_eq!(describe(0x0C, 0x6F, 0x00, 0xFF, 0xFF, false), "Correctable ECC");
        assert_eq!(
            describe(0x0C, 0x6F, 0x01, 0xFF, 0x12, false),
            "Uncorrectable ECC (memory module/device 0x12)"
        );
        assert_eq!(severity(0x0C, 0x6F, 0x00), Severity::Warning);
        assert_eq!(severity(0x0C, 0x6F, 0x01), Severity::Critical);
        assert_eq!(describe(0x07, 0x6F, 0x00, 0xFF, 0xFF, false), "IERR");
        assert_eq!(severity(0x07, 0x6F, 0x00), Severity::Critical);
        assert_eq!(severity(0x07, 0x6F, 0x01), Severity::Critical);
        assert_eq!(severity(0x07, 0x6F, 0x07), Severity::Info);
    }

    #[test]
    fn firmware_progress_codes() {
        assert_eq!(
            describe(0x0F, 0x6F, 0x00, 0x01, 0xFF, false),
            "System Firmware Error (POST Error) (No system memory is physically installed)"
        );
        assert_eq!(
            describe(0x0F, 0x6F, 0x02, 0x13, 0xFF, false),
            "System Firmware Progress (Starting operating system boot process)"
        );
        assert_eq!(describe(0x0F, 0x6F, 0x01, 0xFF, 0xFF, false), "System Firmware Hang");
        assert_eq!(
            describe(0x0F, 0x6F, 0x02, 0x7A, 0xFF, false),
            "System Firmware Progress (progress code 0x7A)"
        );
        assert_eq!(severity(0x0F, 0x6F, 0x02), Severity::Info);
        assert_eq!(severity(0x0F, 0x6F, 0x00), Severity::Critical);
    }

    #[test]
    fn event_logging_disabled() {
        assert_eq!(describe(0x10, 0x6F, 0x02, 0xFF, 0xFF, false), "Log Area Reset/Cleared");
        assert_eq!(describe(0x10, 0x6F, 0x05, 0xFF, 75, false), "SEL Almost Full (75% full)");
        assert_eq!(
            describe(0x10, 0x6F, 0x01, 0x6F, 0x11, false),
            "Event Type Logging Disabled (event/reading type 0x6F, assertion offset 0x01)"
        );
        assert_eq!(severity(0x10, 0x6F, 0x02), Severity::Info);
        assert_eq!(severity(0x10, 0x6F, 0x04), Severity::Warning);
    }

    #[test]
    fn system_event_and_watchdog() {
        assert_eq!(
            describe(0x12, 0x6F, 0x04, 0x05, 0xFF, false),
            "PEF Action (Alert, Reset)"
        );
        assert_eq!(
            describe(0x12, 0x6F, 0x05, 0x00, 0xFF, false),
            "Timestamp Clock Synch (SEL timestamp clock updated, first of pair)"
        );
        assert_eq!(
            describe(0x23, 0x6F, 0x01, 0x24, 0xFF, false),
            "Hard Reset (timer use: SMS/OS, interrupt: NMI)"
        );
        assert_eq!(describe(0x23, 0x6F, 0x00, 0xFF, 0xFF, false), "Timer expired, status only");
        assert_eq!(severity(0x23, 0x6F, 0x01), Severity::Warning);
    }

    #[test]
    fn boot_and_version() {
        assert_eq!(
            describe(0x1D, 0x6F, 0x07, 0x01, 0x01, false),
            "System Restart (cause: Chassis Control command, channel 1)"
        );
        assert_eq!(describe(0x1D, 0x6F, 0x00, 0xFF, 0xFF, false), "Initiated by power up");
        assert_eq!(
            describe(0x2B, 0x6F, 0x07, 0x09, 0xFF, false),
            "Software or F/W Change detected with associated Entity was successful (system firmware (EFI / BIOS) change)"
        );
        assert_eq!(describe(0x20, 0x6F, 0x01, 0xFF, 0xFF, false), "Run-time Critical Stop");
        assert_eq!(severity(0x20, 0x6F, 0x01), Severity::Critical);
        assert_eq!(describe(0x05, 0x6F, 0x00, 0xFF, 0xFF, false), "General Chassis Intrusion");
        assert_eq!(severity(0x05, 0x6F, 0x00), Severity::Warning);
    }

    #[test]
    fn fallbacks() {
        assert_eq!(describe(0x08, 0x6F, 0x0D, 0xFF, 0xFF, false), "Sensor-specific offset 0x0D");
        assert_eq!(describe(0x01, 0x6F, 0x02, 0xFF, 0xFF, false), "Sensor-specific offset 0x02");
        assert_eq!(describe(0xC0, 0x6F, 0x03, 0xFF, 0xFF, false), "OEM event 0x03");
        assert_eq!(describe(0xD0, 0x6F, 0x01, 0x12, 0x34, false), "OEM event 0x01 (data 0x12 0x34)");
        assert_eq!(describe(0x01, 0x72, 0x05, 0xFF, 0xFF, false), "OEM event 0x05");
        assert_eq!(describe(0x01, 0x00, 0x00, 0xFF, 0xFF, false), "Event type 0x00, offset 0x00");
        assert_eq!(describe(0x01, 0x30, 0x02, 0xFF, 0xFF, false), "Event type 0x30, offset 0x02");
        assert_eq!(severity(0xC0, 0x6F, 0x01), Severity::Info);
        assert_eq!(severity(0x01, 0x72, 0x01), Severity::Info);
    }

    #[test]
    fn every_known_offset_is_nonempty() {
        for st in 0u8..=0x2C {
            assert!(!sensor_type_name(st).is_empty());
            for off in 0u8..=0x0F {
                let s = describe(st, 0x6F, off, 0xFF, 0xFF, false);
                assert!(!s.is_empty());
                let _ = severity(st, 0x6F, off);
            }
        }
        for et in 0x01u8..=0x0C {
            for off in 0u8..=0x0F {
                assert!(!describe(0x01, et, off, 0, 0, false).is_empty());
            }
        }
    }
}
