//! Raw ConDrv plumbing: server/reference handles, IOCTLs, packet structs.

use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::System::IO::DeviceIoControl;

#[repr(C)]
struct UNICODE_STRING {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}
#[repr(C)]
struct OBJECT_ATTRIBUTES {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UNICODE_STRING,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_qos: *mut c_void,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct IO_STATUS_BLOCK {
    pub status: isize, // NTSTATUS / PVOID union
    pub information: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtOpenFile(
        handle: *mut HANDLE,
        access: u32,
        oa: *mut OBJECT_ATTRIBUTES,
        iosb: *mut IO_STATUS_BLOCK,
        share: u32,
        options: u32,
    ) -> i32;
}

const OBJ_INHERIT: u32 = 0x2;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_RW_SYNC: u32 = 0x8000_0000 | 0x4000_0000 | 0x0010_0000;

fn open(name: &str, access: u32, parent: Option<HANDLE>, inherit: bool, options: u32) -> Result<HANDLE, i32> {
    let mut w: Vec<u16> = name.encode_utf16().collect();
    let len = (w.len() * 2) as u16;
    w.push(0);
    let mut us = UNICODE_STRING { length: len, maximum_length: len + 2, buffer: w.as_mut_ptr() };
    let mut oa = OBJECT_ATTRIBUTES {
        length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        root_directory: parent.unwrap_or(HANDLE(std::ptr::null_mut())),
        object_name: &mut us,
        attributes: OBJ_CASE_INSENSITIVE | if inherit { OBJ_INHERIT } else { 0 },
        security_descriptor: std::ptr::null_mut(),
        security_qos: std::ptr::null_mut(),
    };
    let mut iosb = IO_STATUS_BLOCK::default();
    let mut h = HANDLE(std::ptr::null_mut());
    let st = unsafe { NtOpenFile(&mut h, access, &mut oa, &mut iosb, 7, options) };
    if st >= 0 {
        Ok(h)
    } else {
        Err(st)
    }
}

pub fn create_server_handle(inheritable: bool) -> Result<HANDLE, i32> {
    open("\\Device\\ConDrv\\Server", GENERIC_ALL, None, inheritable, 0)
}

pub fn create_client_handle(server: HANDLE, name: &str, inheritable: bool) -> Result<HANDLE, i32> {
    open(name, GENERIC_RW_SYNC, Some(server), inheritable, FILE_SYNCHRONOUS_IO_NONALERT)
}

pub const fn ctl_code(function: u32, method: u32) -> u32 {
    // FILE_DEVICE_CONSOLE = 0x50, FILE_ANY_ACCESS = 0
    (0x50 << 16) | (function << 2) | method
}
const METHOD_OUT_DIRECT: u32 = 2;
const METHOD_NEITHER: u32 = 3;
pub const IOCTL_READ_IO: u32 = ctl_code(1, METHOD_OUT_DIRECT);
pub const IOCTL_COMPLETE_IO: u32 = ctl_code(2, METHOD_NEITHER);
pub const IOCTL_READ_INPUT: u32 = ctl_code(3, METHOD_NEITHER);
pub const IOCTL_WRITE_OUTPUT: u32 = ctl_code(4, METHOD_NEITHER);
pub const IOCTL_SET_SERVER_INFORMATION: u32 = ctl_code(7, METHOD_NEITHER);

pub const CONSOLE_IO_CONNECT: u32 = 1;
pub const CONSOLE_IO_DISCONNECT: u32 = 2;
pub const CONSOLE_IO_CREATE_OBJECT: u32 = 3;
pub const CONSOLE_IO_CLOSE_OBJECT: u32 = 4;
pub const CONSOLE_IO_RAW_WRITE: u32 = 5;
pub const CONSOLE_IO_RAW_READ: u32 = 6;
pub const CONSOLE_IO_USER_DEFINED: u32 = 7;
pub const CONSOLE_IO_RAW_FLUSH: u32 = 8;

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct LUID {
    pub low: u32,
    pub high: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct CD_IO_DESCRIPTOR {
    pub identifier: LUID,
    pub process: usize,
    pub object: usize,
    pub function: u32,
    pub input_size: u32,
    pub output_size: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct CD_IO_BUFFER_DESCRIPTOR {
    pub data: usize,
    pub size: u32,
    pub offset: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct CD_IO_COMPLETE {
    pub identifier: LUID,
    pub io_status: IO_STATUS_BLOCK,
    pub write: CD_IO_BUFFER_DESCRIPTOR,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct CD_IO_OPERATION {
    pub identifier: LUID,
    pub buffer: CD_IO_BUFFER_DESCRIPTOR,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CD_IO_SERVER_INFORMATION {
    pub input_available_event: HANDLE,
}

/// Size of the packet area we hand to READ_IO (descriptor + API message union, generously padded).
pub const PACKET_SIZE: usize = 1024;

#[repr(C, align(8))]
pub struct Packet {
    pub bytes: [u8; PACKET_SIZE],
}
impl Packet {
    pub fn new() -> Box<Packet> {
        Box::new(Packet { bytes: [0; PACKET_SIZE] })
    }
    pub fn descriptor(&self) -> CD_IO_DESCRIPTOR {
        unsafe { std::ptr::read(self.bytes.as_ptr() as *const CD_IO_DESCRIPTOR) }
    }
    /// API number for CONSOLE_IO_USER_DEFINED packets (first u32 after the descriptor).
    pub fn api_number(&self) -> u32 {
        unsafe { std::ptr::read(self.bytes.as_ptr().add(std::mem::size_of::<CD_IO_DESCRIPTOR>()) as *const u32) }
    }
}

thread_local! {
    static IO_EVENT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

fn io_event() -> HANDLE {
    IO_EVENT.with(|e| {
        if e.get() == 0 {
            let h = unsafe { windows::Win32::System::Threading::CreateEventW(None, true, false, windows::core::PCWSTR::null()) }
                .unwrap_or_default();
            e.set(h.0 as isize);
        }
        HANDLE(e.get() as *mut c_void)
    })
}

/// Overlapped DeviceIoControl so several threads can have requests in flight on one server handle.
pub fn ioctl(h: HANDLE, code: u32, input: Option<(*const c_void, u32)>, output: Option<(*mut c_void, u32)>) -> windows::core::Result<u32> {
    use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    let mut written = 0u32;
    let mut ov = OVERLAPPED { hEvent: io_event(), ..Default::default() };
    unsafe {
        let r = DeviceIoControl(
            h,
            code,
            input.map(|i| i.0),
            input.map_or(0, |i| i.1),
            output.map(|o| o.0),
            output.map_or(0, |o| o.1),
            Some(&mut written),
            Some(&mut ov),
        );
        match r {
            Ok(()) => {}
            Err(e) if e.code() == windows::core::HRESULT(0x800703E5u32 as i32) => {
                GetOverlappedResult(h, &ov, &mut written, true)?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(written)
}

pub fn set_server_information(server: HANDLE, event: HANDLE) -> windows::core::Result<()> {
    let info = CD_IO_SERVER_INFORMATION { input_available_event: event };
    ioctl(server, IOCTL_SET_SERVER_INFORMATION, Some((&info as *const _ as *const c_void, std::mem::size_of_val(&info) as u32)), None)
        .map(|_| ())
}

/// Fetch the next packet. `reply` optionally completes the previous one in the same call.
pub fn read_io(server: HANDLE, reply: Option<&CD_IO_COMPLETE>, packet: &mut Packet) -> windows::core::Result<()> {
    ioctl(
        server,
        IOCTL_READ_IO,
        reply.map(|r| (r as *const _ as *const c_void, std::mem::size_of::<CD_IO_COMPLETE>() as u32)),
        Some((packet.bytes.as_mut_ptr() as *mut c_void, PACKET_SIZE as u32)),
    )
    .map(|_| ())
}

pub fn complete_io(server: HANDLE, c: &CD_IO_COMPLETE) -> windows::core::Result<()> {
    ioctl(server, IOCTL_COMPLETE_IO, Some((c as *const _ as *const c_void, std::mem::size_of::<CD_IO_COMPLETE>() as u32)), None).map(|_| ())
}

pub fn read_input(server: HANDLE, id: LUID, buf: &mut [u8], offset: u32) -> windows::core::Result<()> {
    let op = CD_IO_OPERATION {
        identifier: id,
        buffer: CD_IO_BUFFER_DESCRIPTOR { data: buf.as_mut_ptr() as usize, size: buf.len() as u32, offset },
    };
    ioctl(server, IOCTL_READ_INPUT, Some((&op as *const _ as *const c_void, std::mem::size_of::<CD_IO_OPERATION>() as u32)), None)
        .map(|_| ())
}

pub fn write_output(server: HANDLE, id: LUID, buf: &[u8], offset: u32) -> windows::core::Result<()> {
    let op =
        CD_IO_OPERATION { identifier: id, buffer: CD_IO_BUFFER_DESCRIPTOR { data: buf.as_ptr() as usize, size: buf.len() as u32, offset } };
    ioctl(server, IOCTL_WRITE_OUTPUT, Some((&op as *const _ as *const c_void, std::mem::size_of::<CD_IO_OPERATION>() as u32)), None)
        .map(|_| ())
}
