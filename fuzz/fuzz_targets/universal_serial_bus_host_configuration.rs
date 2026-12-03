//! Fuzz the descriptor parsers with whatever a device chose to send.
//!
//! The input is one byte string, handed to the device descriptor parser, the control packet size
//! reader, the configuration header, interface and endpoint parsers, the typed configuration walk,
//! the matches to a boot keyboard, a boot mouse, a hub, a mass storage interface, any human
//! interface device and a serial port, and to the hub descriptor and status parsers and the status
//! change bitmap reader. A walk refuses a string shorter than its `wTotalLength`, so each is run a
//! second time with that field set to the string's length, which reaches the walk on every input.
//! The crate's Kani harnesses prove the walk and the interrupt matches total up to 25 bytes in any
//! shape, the mass storage match up to 32, the human interface device match in one 34-byte shape,
//! the serial port match in one 67-byte shape, and the walk and the keyboard match up to 41 bytes
//! in one fixed shape; this reaches the longer, composite configurations a real device sends, with
//! lengths and types that disagree with each other (fuzz/README.md).

#![no_main]

use libfuzzer_sys::fuzz_target;
use universal_serial_bus_host::boot_keyboard::find_boot_keyboard;
use universal_serial_bus_host::boot_mouse::find_boot_mouse;
use universal_serial_bus_host::communications_device::{
    MAXIMUM_SERIAL_PROTOCOL, find_abstract_control_model,
};
use universal_serial_bus_host::descriptor::{
    ConfigurationHeader, ConfigurationWalk, DeviceDescriptor, EndpointDescriptor,
    InterfaceDescriptor, Speed, WalkedDescriptor, control_maximum_packet_bytes,
    control_packet_size_code,
};
use universal_serial_bus_host::hub::{
    HubDescriptor, HubStatus, PortStatus, StatusChange, find_hub,
};
use universal_serial_bus_host::human_interface_device::find_human_interface_device;
use universal_serial_bus_host::mass_storage::find_mass_storage;

fuzz_target!(|data: &[u8]| {
    if let Ok(device) = DeviceDescriptor::parse(data) {
        for speed in [Speed::Low, Speed::Full, Speed::High, Speed::Super] {
            let _ = control_maximum_packet_bytes(device.control_packet_size_code, speed);
        }
    }
    if let Ok(code) = control_packet_size_code(data) {
        let _ = control_maximum_packet_bytes(code, Speed::Full);
    }
    let _ = ConfigurationHeader::parse(data);
    let _ = InterfaceDescriptor::parse(data);
    let _ = EndpointDescriptor::parse(data);
    let _ = PortStatus::parse(data);
    let _ = HubStatus::parse(data);
    hub(data);

    walk(data);
    if data.len() >= 4 {
        let mut whole = data.to_vec();
        let total = u16::try_from(whole.len()).unwrap_or(u16::MAX);
        whole[2..4].copy_from_slice(&total.to_le_bytes());
        walk(&whole);
    }
});

/// The properties the walks exist for: each endpoint is paired with the last interface before
/// it, and a keyboard answer names an endpoint that the bytes held with a packet size the match
/// accepted (at least a boot report), never a panic or an overrun.
fn walk(configuration: &[u8]) {
    if let Ok(descriptors) = ConfigurationWalk::new(configuration) {
        let mut last = None;
        for descriptor in descriptors.map_while(Result::ok) {
            match descriptor {
                WalkedDescriptor::Interface(interface) => last = Some(interface),
                WalkedDescriptor::Endpoint {
                    interface_descriptor: interface,
                    endpoint_descriptor: endpoint,
                    ..
                } => {
                    assert_eq!(last, Some(interface));
                    assert_eq!(endpoint.number_and_direction & 0x70, 0);
                }
                _ => {}
            }
        }
    }
    if let Ok(keyboard) = find_boot_keyboard(configuration) {
        assert!(keyboard.endpoint & 0x80 != 0);
        assert!(keyboard.endpoint & 0x0f != 0);
        assert!(keyboard.maximum_packet_bytes >= 8);
    }
    if let Ok(mouse) = find_boot_mouse(configuration) {
        assert!(mouse.endpoint & 0x80 != 0);
        assert!(mouse.endpoint & 0x0f != 0);
        assert!(mouse.maximum_packet_bytes >= 3);
    }
    if let Ok(storage) = find_mass_storage(configuration) {
        assert!(storage.bulk_in_endpoint & 0x80 != 0 && storage.bulk_in_endpoint & 0x0f != 0);
        assert!(storage.bulk_out_endpoint & 0x80 == 0 && storage.bulk_out_endpoint & 0x0f != 0);
        assert!(
            storage.bulk_in_maximum_packet_bytes != 0 && storage.bulk_out_maximum_packet_bytes != 0
        );
    }
    if let Ok(hub) = find_hub(configuration) {
        assert!(hub.endpoint & 0x80 != 0);
        assert!(hub.endpoint & 0x0f != 0);
        assert!(hub.maximum_packet_bytes >= 1);
    }
    if let Ok(device) = find_human_interface_device(configuration) {
        assert!(device.endpoint & 0x80 != 0 && device.endpoint & 0x0f != 0);
        assert!(device.maximum_packet_bytes != 0 && device.report_descriptor_bytes != 0);
    }
    if let Ok(serial) = find_abstract_control_model(configuration) {
        assert!(
            serial.notification_endpoint & 0x80 != 0 && serial.notification_endpoint & 0x0f != 0
        );
        assert!(serial.bulk_in_endpoint & 0x80 != 0 && serial.bulk_in_endpoint & 0x0f != 0);
        assert!(serial.bulk_out_endpoint & 0x80 == 0 && serial.bulk_out_endpoint & 0x0f != 0);
        assert!(serial.protocol <= MAXIMUM_SERIAL_PROTOCOL);
        assert!(
            serial.bulk_in_maximum_packet_bytes != 0 && serial.bulk_out_maximum_packet_bytes != 0
        );
    }
}

/// A hub descriptor read from the front of the input, and the rest of the input read as its status
/// change bitmap: no port named past the count, and the ports in ascending order.
fn hub(data: &[u8]) {
    let Ok(hub) = HubDescriptor::parse(data) else {
        return;
    };
    let bitmap = data.get(usize::from(data[0])..).unwrap_or_default();
    let Ok(changes) = hub.status_changes(bitmap) else {
        return;
    };
    let mut last = None;
    for change in changes {
        let number = match change {
            StatusChange::Hub => 0,
            StatusChange::Port(port) => port.get(),
        };
        assert!(number <= hub.ports);
        assert!(last < Some(number));
        last = Some(number);
    }
}
