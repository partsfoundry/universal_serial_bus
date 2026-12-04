//! **Device states: where a device stands, as the host tracks it** (USB 2.0 section 9.1.1).
//!
//! A device moves through six visible states (USB 2.0 Table 9-1 and Figure 9-1): attached,
//! powered, default, address, configured and suspended. Bus events and two standard requests move
//! it. A hub port that powers the device, a reset, `SET_ADDRESS`, `SET_CONFIGURATION`, a quiet bus
//! that suspends it and the bus activity that resumes it. [`DeviceState::transition`] takes the
//! state the host last saw and one [`DeviceEvent`], and answers the next state or a
//! [`TransitionError`] that names why chapter 9 does not allow that event in that state. It never
//! moves silently: an event the chapter leaves unspecified in a state, or forbids, is a refusal.
//!
//! The model is pure computation. It sends nothing and waits for nothing: the reset recovery time
//! and the two milliseconds a device may take to settle after `SET_ADDRESS` (USB 2.0 section
//! 9.2.6.3) belong to the caller's host controller driver, and so does any state a device class
//! adds.
//!
//! **A request is an event only once the device has acknowledged it.** A device answers a
//! `SET_CONFIGURATION` whose value names none of its configurations with a request error (USB 2.0
//! section 9.4.7), and a request that stalls changes no state. So a caller hands
//! [`DeviceEvent::SetBusAddress`] and [`DeviceEvent::SetConfiguration`] to the model after the
//! status stage completes, and checks a configuration value against the device's configuration
//! descriptors ([`crate::descriptor::ConfigurationHeader`]) itself.

use core::num::NonZeroU8;

/// The highest address `SET_ADDRESS` may assign (USB 2.0 section 9.4.6): addresses are seven bits,
/// and 0 is the default address every device answers at after a reset.
pub const MAXIMUM_BUS_ADDRESS: u8 = 127;

/// **An address the host assigned**, from 1 to [`MAXIMUM_BUS_ADDRESS`]. The default address 0
/// is not one: a device at address 0 is in [`DeviceState::Default`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BusAddress(u8);

impl BusAddress {
    /// The assigned address `bus_address`, or `None` for 0 (the default address) and for anything
    /// above [`MAXIMUM_BUS_ADDRESS`].
    ///
    /// # Errors
    ///
    /// `None` when `bus_address` is 0 or above [`MAXIMUM_BUS_ADDRESS`].
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::device_state::BusAddress;
    ///
    /// assert_eq!(BusAddress::new(5).map(BusAddress::get), Some(5));
    /// assert_eq!(BusAddress::new(0), None);
    /// assert_eq!(BusAddress::new(128), None);
    /// ```
    pub const fn new(bus_address: u8) -> Option<BusAddress> {
        if bus_address == 0 || bus_address > MAXIMUM_BUS_ADDRESS {
            return None;
        }
        Some(BusAddress(bus_address))
    }

    /// The address as the number a setup packet's device field carries.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::device_state::BusAddress;
    ///
    /// assert_eq!(BusAddress::new(127).map(BusAddress::get), Some(127));
    /// ```
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<BusAddress> for u8 {
    /// The address as [`BusAddress::get`] gives it, for a builder that takes a number, such as
    /// [`SetupPacket::set_bus_address`](crate::request::SetupPacket::set_bus_address).
    fn from(bus_address: BusAddress) -> u8 {
        bus_address.get()
    }
}

/// **A state in which the device is powered and awake**: the four states a suspended device
/// returns to on resume (USB 2.0 section 9.1.1.6). [`DeviceState`] holds the same four, and
/// [`DeviceState::Suspended`] holds one of these to say which it left.
///
/// A later release may add a state, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AwakeState {
    /// Powered, not yet reset ([`DeviceState::Powered`]).
    Powered,
    /// Reset, answering at address 0 ([`DeviceState::Default`]).
    Default,
    /// Answering at an assigned address, not configured ([`DeviceState::Addressed`]).
    Addressed {
        /// The address `SET_ADDRESS` assigned.
        bus_address: BusAddress,
    },
    /// Configured ([`DeviceState::Configured`]).
    Configured {
        /// The address `SET_ADDRESS` assigned.
        bus_address: BusAddress,
        /// (`configuration`, `bConfigurationValue` in USB 2.0 Table 9-10): the configuration
        /// `SET_CONFIGURATION` selected.
        #[doc(alias = "bConfigurationValue")]
        configuration: NonZeroU8,
    },
}

/// **A device's visible state** (USB 2.0 Table 9-1 and Figure 9-1), as the host tracks it. A
/// device the host has just found on a port starts in [`DeviceState::Attached`], and
/// [`DeviceState::transition`] moves it.
///
/// A later release may add a state, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DeviceState {
    /// Attached to a port that gives it no power (USB 2.0 section 9.1.1.1).
    Attached,
    /// Powered, but not yet reset, so it answers no request (USB 2.0 sections 9.1.1.2 and
    /// 9.1.1.3).
    Powered,
    /// Reset, and answering at the default address 0 (USB 2.0 section 9.1.1.3).
    Default,
    /// Answering at the address the host assigned, with no configuration selected (USB 2.0
    /// section 9.1.1.4).
    Addressed {
        /// The address `SET_ADDRESS` assigned.
        bus_address: BusAddress,
    },
    /// Configured: its functions are usable (USB 2.0 section 9.1.1.5).
    Configured {
        /// The address `SET_ADDRESS` assigned.
        bus_address: BusAddress,
        /// (`configuration`, `bConfigurationValue` in USB 2.0 Table 9-10): the configuration
        /// `SET_CONFIGURATION` selected.
        #[doc(alias = "bConfigurationValue")]
        configuration: NonZeroU8,
    },
    /// Suspended after the bus fell quiet (USB 2.0 section 9.1.1.6). A device keeps its address
    /// and configuration while suspended, and `previous` is the state it returns to on resume.
    Suspended {
        /// The state the device was in when it suspended.
        previous: AwakeState,
    },
}

impl From<AwakeState> for DeviceState {
    /// The device state that `awake` names.
    fn from(awake: AwakeState) -> DeviceState {
        DeviceState::awake(awake)
    }
}

/// **What happened to a device**: a bus event or a standard request the device acknowledged (USB
/// 2.0 Figure 9-1).
///
/// A later release may add an event, so a `match` on it ends in a wildcard arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DeviceEvent {
    /// The hub port began to power the device: "hub configured" in USB 2.0 Figure 9-1 (section
    /// 9.1.1.2).
    PowerOn,
    /// The device lost power: "power interruption", or a hub reset or deconfigured, in USB 2.0
    /// Figure 9-1 (section 9.1.1.2).
    PowerOff,
    /// The port signaled a reset (USB 2.0 sections 9.1.1.3 and 7.1.7.5).
    Reset,
    /// The device acknowledged `SET_ADDRESS` to `bus_address` (USB 2.0 section 9.4.6). The value 0
    /// returns it to the default address.
    #[doc(alias = "SET_ADDRESS")]
    SetBusAddress {
        /// The address the request's `wValue` carried.
        bus_address: u8,
    },
    /// The device acknowledged `SET_CONFIGURATION` to `value` (USB 2.0 section 9.4.7). The value 0
    /// deconfigures it.
    SetConfiguration {
        /// (`value`, `bConfigurationValue` in USB 2.0 Table 9-10): the configuration the request's
        /// `wValue` carried.
        #[doc(alias = "bConfigurationValue")]
        value: u8,
    },
    /// The bus fell quiet long enough for the device to suspend: "bus inactive" in USB 2.0 Figure
    /// 9-1 (section 9.1.1.6).
    Suspend,
    /// The bus became active again, by the host's resume signaling or the device's remote wakeup:
    /// "bus activity" in USB 2.0 Figure 9-1 (section 9.1.1.6).
    Resume,
}

/// **Why chapter 9 does not allow an event in a state.** Each names the rule, so a driver that
/// reaches one reports a bug in its own sequence and not a broken device.
///
/// A later release may add a refusal, or a field to one, so a `match` on it ends in a wildcard
/// arm and a pattern on a variant's fields ends in `..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransitionError {
    /// The device has no power, so it cannot be reset, suspended, sent a request or lose power
    /// again (USB 2.0 section 9.1.1.1).
    NotPowered,
    /// The device already has power, so it cannot be powered on again (USB 2.0 section 9.1.1.2).
    AlreadyPowered,
    /// The device is powered but has not been reset, and it answers no request until it is (USB
    /// 2.0 section 9.1.1.3).
    NotReset,
    /// The device is suspended. It answers no request and cannot suspend again until it resumes
    /// (USB 2.0 section 9.1.1.6).
    Suspended,
    /// The device is not suspended, so it cannot resume (USB 2.0 section 9.1.1.6).
    NotSuspended,
    /// `SET_ADDRESS` carried an address above [`MAXIMUM_BUS_ADDRESS`], for which chapter 9
    /// leaves the device's behavior unspecified (USB 2.0 section 9.4.6).
    #[non_exhaustive]
    BusAddressAboveMaximum {
        /// The address the request carried.
        bus_address: u8,
    },
    /// `SET_ADDRESS` reached a configured device, for which chapter 9 leaves the device's
    /// behavior unspecified (USB 2.0 section 9.4.6). Deconfigure it first.
    BusAddressWhileConfigured,
    /// `SET_CONFIGURATION` reached a device in the default state, for which chapter 9 leaves the
    /// device's behavior unspecified (USB 2.0 section 9.4.7). Assign it an address first.
    ConfigurationWithoutBusAddress,
}

/// One line in lower case with no closing period, naming the rule and any field a variant
/// carries, so a caller can print the refusal on its own or after its own context.
impl core::fmt::Display for TransitionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotPowered => f.write_str("the device has no power"),
            Self::AlreadyPowered => f.write_str("the device already has power"),
            Self::NotReset => f.write_str("the device answers no request until it is reset"),
            Self::Suspended => f.write_str("the device is suspended"),
            Self::NotSuspended => f.write_str("the device is not suspended"),
            Self::BusAddressAboveMaximum { bus_address } => write!(
                f,
                "bus address {bus_address} is above the highest bus address, \
                 {MAXIMUM_BUS_ADDRESS}"
            ),
            Self::BusAddressWhileConfigured => {
                f.write_str("SET_ADDRESS sent to a configured device")
            }
            Self::ConfigurationWithoutBusAddress => {
                f.write_str("SET_CONFIGURATION sent to a device with no bus address")
            }
        }
    }
}

/// A refusal wraps no other error, so `source` is `None`.
impl core::error::Error for TransitionError {}

impl DeviceState {
    /// **The state after `event`**, or the refusal chapter 9 gives it in this state (USB 2.0
    /// Figure 9-1, sections 9.1.1 and 9.4).
    ///
    /// - [`DeviceEvent::PowerOn`] moves an attached device to powered, and
    ///   [`DeviceEvent::PowerOff`] returns any powered device, suspended or not, to attached.
    /// - [`DeviceEvent::Reset`] moves any powered device to default, suspended or not, and forgets
    ///   the address and the configuration: reset signaling is bus activity.
    /// - [`DeviceEvent::SetBusAddress`] in default moves to address, or stays in default for address
    ///   0. In address it takes the new address, or returns to default for 0.
    /// - [`DeviceEvent::SetConfiguration`] in address moves to configured, or stays in address for
    ///   0. In configured it takes the new configuration, or returns to address for 0.
    /// - [`DeviceEvent::Suspend`] suspends a powered device that is awake, and
    ///   [`DeviceEvent::Resume`] returns a suspended one to the state it left.
    ///
    /// # Errors
    ///
    /// A [`TransitionError`] for every event chapter 9 forbids or leaves unspecified here.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::device_state::{DeviceEvent, DeviceState, TransitionError};
    ///
    /// # fn main() -> Result<(), TransitionError> {
    /// let state = DeviceState::Attached
    ///     .transition(DeviceEvent::PowerOn)?
    ///     .transition(DeviceEvent::Reset)?
    ///     .transition(DeviceEvent::SetBusAddress { bus_address: 5 })?
    ///     .transition(DeviceEvent::SetConfiguration { value: 1 })?;
    /// assert!(matches!(state, DeviceState::Configured { .. }));
    /// assert_eq!(state.bus_address(), Some(5));
    ///
    /// // A configured device is deconfigured before it takes a new address.
    /// assert_eq!(
    ///     state.transition(DeviceEvent::SetBusAddress { bus_address: 6 }),
    ///     Err(TransitionError::BusAddressWhileConfigured)
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub const fn transition(self, event: DeviceEvent) -> Result<DeviceState, TransitionError> {
        match event {
            DeviceEvent::PowerOn => match self {
                DeviceState::Attached => Ok(DeviceState::Powered),
                _ => Err(TransitionError::AlreadyPowered),
            },
            DeviceEvent::PowerOff => match self {
                DeviceState::Attached => Err(TransitionError::NotPowered),
                _ => Ok(DeviceState::Attached),
            },
            DeviceEvent::Reset => match self {
                DeviceState::Attached => Err(TransitionError::NotPowered),
                _ => Ok(DeviceState::Default),
            },
            DeviceEvent::SetBusAddress { bus_address } => self.set_bus_address(bus_address),
            DeviceEvent::SetConfiguration { value } => self.set_configuration(value),
            DeviceEvent::Suspend => match self.awake_state() {
                Ok(previous) => Ok(DeviceState::Suspended { previous }),
                Err(refusal) => Err(refusal),
            },
            DeviceEvent::Resume => match self {
                DeviceState::Suspended { previous } => Ok(DeviceState::awake(previous)),
                DeviceState::Attached => Err(TransitionError::NotPowered),
                _ => Err(TransitionError::NotSuspended),
            },
        }
    }

    /// **The address the device answers requests at**: 0 in default, the assigned address in
    /// address and configured, and `None` while it answers none (attached, powered and not yet
    /// reset, or suspended). It is a number because the default address 0 is not a
    /// [`BusAddress`]; [`DeviceState::assigned_bus_address`] gives the typed address.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::device_state::{DeviceEvent, DeviceState};
    ///
    /// assert_eq!(DeviceState::Default.bus_address(), Some(0));
    /// assert_eq!(DeviceState::Powered.bus_address(), None);
    /// let addressed = DeviceState::Default.transition(DeviceEvent::SetBusAddress { bus_address: 9 });
    /// assert_eq!(addressed.map(DeviceState::bus_address), Ok(Some(9)));
    /// ```
    pub const fn bus_address(self) -> Option<u8> {
        match self {
            DeviceState::Default => Some(0),
            DeviceState::Addressed { bus_address }
            | DeviceState::Configured { bus_address, .. } => Some(bus_address.get()),
            DeviceState::Attached | DeviceState::Powered | DeviceState::Suspended { .. } => None,
        }
    }

    /// **The address `SET_ADDRESS` assigned**, in address and configured, and also in suspended
    /// when the device suspended from one of those, since a device keeps its address while
    /// suspended (USB 2.0 section 9.1.1.6). `None` while the device has no assigned address:
    /// attached, powered, default, or suspended from one of those.
    ///
    /// # Examples
    ///
    /// ```
    /// use universal_serial_bus_host::device_state::{BusAddress, DeviceEvent, DeviceState};
    ///
    /// assert_eq!(DeviceState::Default.assigned_bus_address(), None);
    /// let addressed = DeviceState::Default.transition(DeviceEvent::SetBusAddress { bus_address: 9 });
    /// assert_eq!(addressed.map(DeviceState::assigned_bus_address), Ok(BusAddress::new(9)));
    /// ```
    pub const fn assigned_bus_address(self) -> Option<BusAddress> {
        match self {
            DeviceState::Addressed { bus_address }
            | DeviceState::Configured { bus_address, .. }
            | DeviceState::Suspended {
                previous:
                    AwakeState::Addressed { bus_address } | AwakeState::Configured { bus_address, .. },
            } => Some(bus_address),
            DeviceState::Attached
            | DeviceState::Powered
            | DeviceState::Default
            | DeviceState::Suspended { .. } => None,
        }
    }

    /// The device state that `awake` names.
    const fn awake(awake: AwakeState) -> DeviceState {
        match awake {
            AwakeState::Powered => DeviceState::Powered,
            AwakeState::Default => DeviceState::Default,
            AwakeState::Addressed { bus_address } => DeviceState::Addressed { bus_address },
            AwakeState::Configured {
                bus_address,
                configuration,
            } => DeviceState::Configured {
                bus_address,
                configuration,
            },
        }
    }

    /// This state as an awake one, or the refusal for a device that is not awake: one with no
    /// power, or one already suspended.
    const fn awake_state(self) -> Result<AwakeState, TransitionError> {
        match self {
            DeviceState::Attached => Err(TransitionError::NotPowered),
            DeviceState::Powered => Ok(AwakeState::Powered),
            DeviceState::Default => Ok(AwakeState::Default),
            DeviceState::Addressed { bus_address } => Ok(AwakeState::Addressed { bus_address }),
            DeviceState::Configured {
                bus_address,
                configuration,
            } => Ok(AwakeState::Configured {
                bus_address,
                configuration,
            }),
            DeviceState::Suspended { .. } => Err(TransitionError::Suspended),
        }
    }

    /// The refusal for a request to a device that answers none: no power, not yet reset, or
    /// suspended (USB 2.0 sections 9.1.1.1, 9.1.1.3 and 9.1.1.6). `None` for a device that
    /// answers requests.
    const fn request_refusal(self) -> Option<TransitionError> {
        match self {
            DeviceState::Attached => Some(TransitionError::NotPowered),
            DeviceState::Powered => Some(TransitionError::NotReset),
            DeviceState::Suspended { .. } => Some(TransitionError::Suspended),
            DeviceState::Default
            | DeviceState::Addressed { .. }
            | DeviceState::Configured { .. } => None,
        }
    }

    /// `SET_ADDRESS` (USB 2.0 section 9.4.6).
    const fn set_bus_address(self, bus_address: u8) -> Result<DeviceState, TransitionError> {
        if let Some(refusal) = self.request_refusal() {
            return Err(refusal);
        }
        if bus_address > MAXIMUM_BUS_ADDRESS {
            return Err(TransitionError::BusAddressAboveMaximum { bus_address });
        }
        if let DeviceState::Configured { .. } = self {
            return Err(TransitionError::BusAddressWhileConfigured);
        }
        match BusAddress::new(bus_address) {
            Some(bus_address) => Ok(DeviceState::Addressed { bus_address }),
            None => Ok(DeviceState::Default),
        }
    }

    /// `SET_CONFIGURATION` (USB 2.0 section 9.4.7).
    const fn set_configuration(self, value: u8) -> Result<DeviceState, TransitionError> {
        if let Some(refusal) = self.request_refusal() {
            return Err(refusal);
        }
        let (DeviceState::Addressed { bus_address } | DeviceState::Configured { bus_address, .. }) =
            self
        else {
            return Err(TransitionError::ConfigurationWithoutBusAddress);
        };
        match NonZeroU8::new(value) {
            Some(configuration) => Ok(DeviceState::Configured {
                bus_address,
                configuration,
            }),
            None => Ok(DeviceState::Addressed { bus_address }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern crate std;
    use std::string::ToString;

    const fn bus_address(value: u8) -> BusAddress {
        match BusAddress::new(value) {
            Some(bus_address) => bus_address,
            None => panic!("a bus address from 1 to 127"),
        }
    }

    const fn configuration(value: u8) -> NonZeroU8 {
        match NonZeroU8::new(value) {
            Some(configuration) => configuration,
            None => panic!("a configuration above 0"),
        }
    }

    /// One state of each kind, the suspended ones once for each awake state.
    fn every_kind_of_state() -> [DeviceState; 9] {
        let awake = [
            AwakeState::Powered,
            AwakeState::Default,
            AwakeState::Addressed {
                bus_address: bus_address(3),
            },
            AwakeState::Configured {
                bus_address: bus_address(3),
                configuration: configuration(2),
            },
        ];
        [
            DeviceState::Attached,
            DeviceState::from(awake[0]),
            DeviceState::from(awake[1]),
            DeviceState::from(awake[2]),
            DeviceState::from(awake[3]),
            DeviceState::Suspended { previous: awake[0] },
            DeviceState::Suspended { previous: awake[1] },
            DeviceState::Suspended { previous: awake[2] },
            DeviceState::Suspended { previous: awake[3] },
        ]
    }

    /// The whole life of a device: attach, power, reset, address, configure, deconfigure, suspend,
    /// resume, and the power loss that returns it to attached.
    #[test]
    fn a_device_walks_from_attached_to_configured_and_back() {
        let walk = [
            (DeviceEvent::PowerOn, DeviceState::Powered),
            (DeviceEvent::Reset, DeviceState::Default),
            (
                DeviceEvent::SetBusAddress { bus_address: 7 },
                DeviceState::Addressed {
                    bus_address: bus_address(7),
                },
            ),
            (
                DeviceEvent::SetConfiguration { value: 1 },
                DeviceState::Configured {
                    bus_address: bus_address(7),
                    configuration: configuration(1),
                },
            ),
            (
                DeviceEvent::SetConfiguration { value: 0 },
                DeviceState::Addressed {
                    bus_address: bus_address(7),
                },
            ),
            (
                DeviceEvent::SetConfiguration { value: 2 },
                DeviceState::Configured {
                    bus_address: bus_address(7),
                    configuration: configuration(2),
                },
            ),
            (
                DeviceEvent::Suspend,
                DeviceState::Suspended {
                    previous: AwakeState::Configured {
                        bus_address: bus_address(7),
                        configuration: configuration(2),
                    },
                },
            ),
            (
                DeviceEvent::Resume,
                DeviceState::Configured {
                    bus_address: bus_address(7),
                    configuration: configuration(2),
                },
            ),
            (DeviceEvent::Reset, DeviceState::Default),
            (DeviceEvent::PowerOff, DeviceState::Attached),
        ];
        let mut state = DeviceState::Attached;
        for (event, expected) in walk {
            state = state.transition(event).expect("chapter 9 allows it");
            assert_eq!(state, expected, "after {event:?}");
        }
    }

    /// `SET_ADDRESS` 0 keeps a default device in default and returns an addressed one there, and a
    /// second address replaces the first (USB 2.0 section 9.4.6).
    #[test]
    fn set_bus_address_moves_between_default_and_addressed() {
        assert_eq!(
            DeviceState::Default.transition(DeviceEvent::SetBusAddress { bus_address: 0 }),
            Ok(DeviceState::Default)
        );
        let addressed = DeviceState::Addressed {
            bus_address: bus_address(4),
        };
        assert_eq!(
            addressed.transition(DeviceEvent::SetBusAddress { bus_address: 0 }),
            Ok(DeviceState::Default)
        );
        assert_eq!(
            addressed.transition(DeviceEvent::SetBusAddress { bus_address: 127 }),
            Ok(DeviceState::Addressed {
                bus_address: bus_address(127)
            })
        );
        assert_eq!(
            DeviceState::Default.transition(DeviceEvent::SetBusAddress { bus_address: 1 }),
            Ok(DeviceState::Addressed {
                bus_address: bus_address(1)
            })
        );
    }

    /// The assigned address is the one `SET_ADDRESS` gave, kept through a suspend, and none
    /// before it or at the default address.
    #[test]
    fn the_assigned_bus_address_is_typed_and_survives_a_suspend() {
        let five = bus_address(5);
        let configured = DeviceState::Configured {
            bus_address: five,
            configuration: configuration(1),
        };
        assert_eq!(configured.assigned_bus_address(), Some(five));
        assert_eq!(
            DeviceState::Addressed { bus_address: five }.assigned_bus_address(),
            Some(five)
        );
        let suspended = configured.transition(DeviceEvent::Suspend).expect("awake");
        assert_eq!(suspended.assigned_bus_address(), Some(five));
        assert_eq!(suspended.bus_address(), None);
        let suspended_addressed = DeviceState::Suspended {
            previous: AwakeState::Addressed { bus_address: five },
        };
        assert_eq!(suspended_addressed.assigned_bus_address(), Some(five));
        for state in [
            DeviceState::Attached,
            DeviceState::Powered,
            DeviceState::Default,
            DeviceState::Suspended {
                previous: AwakeState::Default,
            },
            DeviceState::Suspended {
                previous: AwakeState::Powered,
            },
        ] {
            assert_eq!(state.assigned_bus_address(), None, "{state:?}");
        }
        assert_eq!(u8::from(five), 5);
    }

    /// `SET_CONFIGURATION` 0 keeps an addressed device in address (USB 2.0 section 9.4.7).
    #[test]
    fn set_configuration_zero_leaves_an_addressed_device_unchanged() {
        let addressed = DeviceState::Addressed {
            bus_address: bus_address(4),
        };
        assert_eq!(
            addressed.transition(DeviceEvent::SetConfiguration { value: 0 }),
            Ok(addressed)
        );
    }

    /// A device suspends from each awake state and resumes to it, and a reset or a power loss
    /// ends a suspend too.
    #[test]
    fn every_awake_state_suspends_and_resumes_to_itself() {
        for state in every_kind_of_state() {
            let Ok(previous) = state.awake_state() else {
                continue;
            };
            let suspended = state.transition(DeviceEvent::Suspend);
            assert_eq!(suspended, Ok(DeviceState::Suspended { previous }));
            let suspended = DeviceState::Suspended { previous };
            assert_eq!(suspended.transition(DeviceEvent::Resume), Ok(state));
            assert_eq!(
                suspended.transition(DeviceEvent::Reset),
                Ok(DeviceState::Default)
            );
            assert_eq!(
                suspended.transition(DeviceEvent::PowerOff),
                Ok(DeviceState::Attached)
            );
            assert_eq!(suspended.bus_address(), None);
        }
    }

    /// Every refusal of a power change, reset, suspend or resume, in every state that gives it.
    #[test]
    fn every_forbidden_bus_event_is_refused() {
        let configured = DeviceState::Configured {
            bus_address: bus_address(3),
            configuration: configuration(1),
        };
        let suspended = DeviceState::Suspended {
            previous: AwakeState::Default,
        };
        let refused = [
            (
                DeviceState::Powered,
                DeviceEvent::PowerOn,
                TransitionError::AlreadyPowered,
            ),
            (
                suspended,
                DeviceEvent::PowerOn,
                TransitionError::AlreadyPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::PowerOff,
                TransitionError::NotPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::Reset,
                TransitionError::NotPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::Suspend,
                TransitionError::NotPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::Resume,
                TransitionError::NotPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::SetBusAddress { bus_address: 1 },
                TransitionError::NotPowered,
            ),
            (
                DeviceState::Attached,
                DeviceEvent::SetConfiguration { value: 1 },
                TransitionError::NotPowered,
            ),
            (suspended, DeviceEvent::Suspend, TransitionError::Suspended),
            (
                DeviceState::Default,
                DeviceEvent::Resume,
                TransitionError::NotSuspended,
            ),
            (
                configured,
                DeviceEvent::Resume,
                TransitionError::NotSuspended,
            ),
        ];
        for (state, event, refusal) in refused {
            assert_eq!(
                state.transition(event),
                Err(refusal),
                "{event:?} in {state:?}"
            );
        }
    }

    /// Every refusal of a standard request, in every state that gives it.
    #[test]
    fn every_forbidden_request_is_refused() {
        let configured = DeviceState::Configured {
            bus_address: bus_address(3),
            configuration: configuration(1),
        };
        let suspended = DeviceState::Suspended {
            previous: AwakeState::Default,
        };
        let refused = [
            (
                DeviceState::Powered,
                DeviceEvent::SetBusAddress { bus_address: 1 },
                TransitionError::NotReset,
            ),
            (
                DeviceState::Powered,
                DeviceEvent::SetConfiguration { value: 1 },
                TransitionError::NotReset,
            ),
            (
                suspended,
                DeviceEvent::SetBusAddress { bus_address: 1 },
                TransitionError::Suspended,
            ),
            (
                suspended,
                DeviceEvent::SetConfiguration { value: 1 },
                TransitionError::Suspended,
            ),
            (
                DeviceState::Default,
                DeviceEvent::SetBusAddress { bus_address: 128 },
                TransitionError::BusAddressAboveMaximum { bus_address: 128 },
            ),
            (
                configured,
                DeviceEvent::SetBusAddress { bus_address: 255 },
                TransitionError::BusAddressAboveMaximum { bus_address: 255 },
            ),
            (
                configured,
                DeviceEvent::SetBusAddress { bus_address: 5 },
                TransitionError::BusAddressWhileConfigured,
            ),
            (
                configured,
                DeviceEvent::SetBusAddress { bus_address: 0 },
                TransitionError::BusAddressWhileConfigured,
            ),
            (
                DeviceState::Default,
                DeviceEvent::SetConfiguration { value: 1 },
                TransitionError::ConfigurationWithoutBusAddress,
            ),
            (
                DeviceState::Default,
                DeviceEvent::SetConfiguration { value: 0 },
                TransitionError::ConfigurationWithoutBusAddress,
            ),
        ];
        for (state, event, refusal) in refused {
            assert_eq!(
                state.transition(event),
                Err(refusal),
                "{event:?} in {state:?}"
            );
        }
    }

    /// Power on, power off and reset in every state.
    #[test]
    fn power_and_reset_reach_every_state() {
        for state in every_kind_of_state() {
            let powered = state != DeviceState::Attached;
            let expected_on = if powered {
                Err(TransitionError::AlreadyPowered)
            } else {
                Ok(DeviceState::Powered)
            };
            assert_eq!(state.transition(DeviceEvent::PowerOn), expected_on);
            let (expected_off, expected_reset) = if powered {
                (Ok(DeviceState::Attached), Ok(DeviceState::Default))
            } else {
                (
                    Err(TransitionError::NotPowered),
                    Err(TransitionError::NotPowered),
                )
            };
            assert_eq!(state.transition(DeviceEvent::PowerOff), expected_off);
            assert_eq!(state.transition(DeviceEvent::Reset), expected_reset);
        }
    }

    #[test]
    fn the_bus_address_is_the_one_the_device_answers_at() {
        let answers = every_kind_of_state().map(DeviceState::bus_address);
        assert_eq!(
            answers,
            [
                None,
                None,
                Some(0),
                Some(3),
                Some(3),
                None,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn an_assigned_bus_address_is_from_one_to_127() {
        for value in 0..=u8::MAX {
            let valid = (1..=127).contains(&value);
            assert_eq!(
                BusAddress::new(value).map(BusAddress::get),
                valid.then_some(value),
                "bus address {value}"
            );
        }
    }

    #[test]
    fn every_refusal_prints_its_rule() {
        let printed = [
            (TransitionError::NotPowered, "the device has no power"),
            (
                TransitionError::AlreadyPowered,
                "the device already has power",
            ),
            (
                TransitionError::NotReset,
                "the device answers no request until it is reset",
            ),
            (TransitionError::Suspended, "the device is suspended"),
            (TransitionError::NotSuspended, "the device is not suspended"),
            (
                TransitionError::BusAddressAboveMaximum { bus_address: 200 },
                "bus address 200 is above the highest bus address, 127",
            ),
            (
                TransitionError::BusAddressWhileConfigured,
                "SET_ADDRESS sent to a configured device",
            ),
            (
                TransitionError::ConfigurationWithoutBusAddress,
                "SET_CONFIGURATION sent to a device with no bus address",
            ),
        ];
        for (refusal, text) in printed {
            assert_eq!(refusal.to_string(), text);
            assert!(core::error::Error::source(&refusal).is_none());
        }
    }
}

#[cfg(kani)]
pub(crate) mod verification {
    use super::*;

    /// Any assigned address.
    pub(crate) fn any_bus_address() -> BusAddress {
        let bus_address: u8 = kani::any();
        kani::assume((1..=MAXIMUM_BUS_ADDRESS).contains(&bus_address));
        BusAddress(bus_address)
    }

    /// Any awake state, with any address and configuration.
    fn any_awake_state() -> AwakeState {
        match kani::any::<u8>() {
            0 => AwakeState::Powered,
            1 => AwakeState::Default,
            2 => AwakeState::Addressed {
                bus_address: any_bus_address(),
            },
            _ => AwakeState::Configured {
                bus_address: any_bus_address(),
                configuration: kani::any(),
            },
        }
    }

    /// Any device state: attached, any awake state, or any awake state suspended.
    fn any_state() -> DeviceState {
        match kani::any::<u8>() {
            0 => DeviceState::Attached,
            1 => DeviceState::Suspended {
                previous: any_awake_state(),
            },
            _ => DeviceState::from(any_awake_state()),
        }
    }

    /// Any event, with any address and configuration value a request can carry.
    fn any_event() -> DeviceEvent {
        match kani::any::<u8>() {
            0 => DeviceEvent::PowerOn,
            1 => DeviceEvent::PowerOff,
            2 => DeviceEvent::Reset,
            3 => DeviceEvent::SetBusAddress {
                bus_address: kani::any(),
            },
            4 => DeviceEvent::SetConfiguration { value: kani::any() },
            5 => DeviceEvent::Suspend,
            _ => DeviceEvent::Resume,
        }
    }

    /// Whether `state` is configured, awake or suspended.
    fn is_configured(state: DeviceState) -> bool {
        matches!(
            state,
            DeviceState::Configured { .. }
                | DeviceState::Suspended {
                    previous: AwakeState::Configured { .. }
                }
        )
    }

    /// Falsification: replayable `falsifications/device_state.verification.the_transition_is_total_and_refuses_what_chapter_9_refuses.patch`
    /// **The transition answers every state and event, and refuses what chapter 9 refuses.** For
    /// every state, with every address and configuration, and every event, with every value a
    /// request carries, [`DeviceState::transition`] never panics. A request is accepted only by a
    /// device in default, address or configured. `SET_ADDRESS` above 127 or to a configured device
    /// and `SET_CONFIGURATION` to a device in default are refused. A power loss ends in attached,
    /// a reset in default, a suspend in suspended from the state it left, and a resume in the
    /// state the suspend left. The state space is small, so the proof is exhaustive with no bound.
    #[kani::proof]
    fn the_transition_is_total_and_refuses_what_chapter_9_refuses() {
        let state = any_state();
        let event = any_event();
        let next = state.transition(event);
        let answers_requests = matches!(
            state,
            DeviceState::Default | DeviceState::Addressed { .. } | DeviceState::Configured { .. }
        );
        match event {
            DeviceEvent::SetBusAddress { bus_address } => {
                assert!(
                    next.is_err() || answers_requests,
                    "only an awake device that was reset"
                );
                assert!(
                    next.is_err() || bus_address <= MAXIMUM_BUS_ADDRESS,
                    "a bus address above 127 is refused"
                );
                assert!(
                    next.is_err() || !matches!(state, DeviceState::Configured { .. }),
                    "SET_ADDRESS in configured is refused"
                );
            }
            DeviceEvent::SetConfiguration { .. } => {
                assert!(
                    next.is_err() || answers_requests,
                    "only an awake device that was reset"
                );
                assert!(
                    next.is_err() || state != DeviceState::Default,
                    "SET_CONFIGURATION in default is refused"
                );
            }
            DeviceEvent::PowerOff => {
                assert!(
                    next.is_err() || next == Ok(DeviceState::Attached),
                    "to attached"
                );
            }
            DeviceEvent::Reset => {
                assert!(
                    next.is_err() || next == Ok(DeviceState::Default),
                    "to default"
                );
            }
            DeviceEvent::Suspend => {
                assert!(
                    next.is_err()
                        || next
                            == state
                                .awake_state()
                                .map(|previous| DeviceState::Suspended { previous }),
                    "suspended from the state it left"
                );
            }
            DeviceEvent::Resume => match state {
                DeviceState::Suspended { previous } => {
                    assert!(
                        next == Ok(DeviceState::from(previous)),
                        "to the state it left"
                    );
                }
                _ => assert!(next.is_err(), "only a suspended device resumes"),
            },
            DeviceEvent::PowerOn => {
                assert!(
                    next == if state == DeviceState::Attached {
                        Ok(DeviceState::Powered)
                    } else {
                        Err(TransitionError::AlreadyPowered)
                    },
                    "only an attached device powers on"
                );
            }
        }
        kani::cover!(next.is_ok() && answers_requests, "a request is accepted");
    }

    /// Falsification: replayable `falsifications/device_state.verification.configured_is_entered_only_when_addressed.patch`
    /// **No sequence of events reaches configured without passing through address.** The proof is
    /// by induction over the sequence, and this harness proves both halves for every state and
    /// event. The base: a device starts in attached, which is not configured. The step: whenever
    /// one event moves a device that is not configured (awake or suspended) into one that is,
    /// the device was in address. So the first configured state of any sequence, of any length,
    /// follows an address state.
    #[kani::proof]
    fn configured_is_entered_only_when_addressed() {
        assert!(!is_configured(DeviceState::Attached), "the base");
        let state = any_state();
        let event = any_event();
        if let Ok(next) = state.transition(event) {
            if is_configured(next) && !is_configured(state) {
                assert!(
                    matches!(state, DeviceState::Addressed { .. }),
                    "configured is entered only when addressed"
                );
            }
        }
        kani::cover!(
            matches!(state, DeviceState::Addressed { .. })
                && matches!(state.transition(event), Ok(DeviceState::Configured { .. })),
            "address moves to configured"
        );
    }
}
