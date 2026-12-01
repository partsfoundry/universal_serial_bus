#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

#[doc(alias = "usb")]
pub mod boot_keyboard;
#[doc(alias = "usb")]
pub mod boot_mouse;
#[doc(alias = "usb")]
#[doc(alias = "cdc")]
#[doc(alias = "acm")]
pub mod communications_device;
#[doc(alias = "usb")]
pub mod descriptor;
#[doc(alias = "usb")]
pub mod device_state;
#[doc(alias = "usb")]
pub mod enumeration;
#[doc(alias = "usb")]
pub mod hub;
#[doc(alias = "hid")]
pub mod human_interface_device;
#[doc(alias = "usb")]
pub mod mass_storage;
#[doc(alias = "usb")]
pub mod request;

pub use descriptor::DescriptorError;

#[cfg(kani)]
mod verification;
