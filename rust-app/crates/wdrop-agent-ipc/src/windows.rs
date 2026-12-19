use crate::Endpoint;
use std::{
    ffi::c_void,
    io::{self, Read, Write},
    os::windows::io::RawHandle,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
        ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_ALL, GetLastError,
        HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Security::{
        ACL, AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, ResetEvent, SetEvent,
            WaitForMultipleObjects,
        },
    },
};

const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const ACL_REVISION: u32 = 2;

struct PipeHandle {
    raw: HANDLE,
    server_side: bool,
}

unsafe impl Send for PipeHandle {}
unsafe impl Sync for PipeHandle {}

impl Drop for PipeHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() && self.raw != INVALID_HANDLE_VALUE {
            if self.server_side {
                unsafe {
                    let _ = DisconnectNamedPipe(self.raw);
                }
            }
            unsafe {
                let _ = CloseHandle(self.raw);
            }
        }
    }
}

struct EventHandle(HANDLE);

unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}

impl EventHandle {
    fn new_manual_reset() -> io::Result<Self> {
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub struct LocalConnection {
    handle: Arc<PipeHandle>,
    event: EventHandle,
    pid: u32,
}

impl LocalConnection {
    pub fn connect(endpoint: &Endpoint) -> io::Result<Self> {
        let name = wide(endpoint.name());
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                let pipe = Arc::new(PipeHandle {
                    raw: handle,
                    server_side: false,
                });
                let event = EventHandle::new_manual_reset()?;
                return Ok(Self {
                    handle: pipe,
                    event,
                    pid: 0,
                });
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY && Instant::now() < deadline {
                unsafe {
                    let _ = WaitNamedPipeW(name.as_ptr(), 50);
                }
                continue;
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            handle: self.handle.clone(),
            event: EventHandle::new_manual_reset()?,
            pid: self.pid,
        })
    }

    pub fn shutdown(&self) {
        unsafe {
            let _ = CancelIoEx(self.handle.raw, std::ptr::null());
        }
    }

    pub fn client_pid(&self) -> Option<u32> {
        (self.pid > 0).then_some(self.pid)
    }

    pub fn raw_handle(&self) -> RawHandle {
        self.handle.raw as RawHandle
    }
}

impl Read for LocalConnection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        unsafe {
            let _ = ResetEvent(self.event.0);
        }
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = self.event.0;
        let mut transferred = 0u32;
        let ok = unsafe {
            ReadFile(
                self.handle.raw,
                buffer.as_mut_ptr().cast(),
                buffer.len().min(u32::MAX as usize) as u32,
                &mut transferred,
                &mut overlapped,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            match err {
                ERROR_IO_PENDING => {
                    let got = unsafe {
                        GetOverlappedResult(self.handle.raw, &overlapped, &mut transferred, 1)
                    };
                    if got == 0 {
                        let wait_err = unsafe { GetLastError() };
                        return map_pipe_read_error(wait_err);
                    }
                }
                other => return map_pipe_read_error(other),
            }
        }
        Ok(transferred as usize)
    }
}

impl Write for LocalConnection {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        unsafe {
            let _ = ResetEvent(self.event.0);
        }
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = self.event.0;
        let mut transferred = 0u32;
        let ok = unsafe {
            WriteFile(
                self.handle.raw,
                buffer.as_ptr().cast(),
                buffer.len().min(u32::MAX as usize) as u32,
                &mut transferred,
                &mut overlapped,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                let got = unsafe {
                    GetOverlappedResult(self.handle.raw, &overlapped, &mut transferred, 1)
                };
                if got == 0 {
                    return Err(map_pipe_write_error(unsafe { GetLastError() }));
                }
            } else {
                return Err(map_pipe_write_error(err));
            }
        }
        Ok(transferred as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Named pipe writes are immediately visible to the peer once WriteFile completes.
        // Calling FlushFileBuffers on a named pipe blocks until the peer drains all bytes,
        // which causes full-duplex deadlocks.
        Ok(())
    }
}

pub struct LocalListener {
    endpoint: Endpoint,
    running: Arc<AtomicBool>,
    stop_event: EventHandle,
    next_instance: Mutex<Option<PipeHandle>>,
}

impl LocalListener {
    pub fn bind(endpoint: &Endpoint) -> io::Result<Self> {
        let first = create_pipe_instance(endpoint.name(), true)?;
        let stop_event = EventHandle::new_manual_reset()?;
        Ok(Self {
            endpoint: endpoint.clone(),
            running: Arc::new(AtomicBool::new(true)),
            stop_event,
            next_instance: Mutex::new(Some(first)),
        })
    }

    pub fn accept(&self) -> io::Result<Option<LocalConnection>> {
        if !self.running.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let instance = match self.next_instance.lock().unwrap().take() {
            Some(existing) => existing,
            None => create_pipe_instance(self.endpoint.name(), false)?,
        };
        let connect_event = EventHandle::new_manual_reset()?;
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = connect_event.0;

        let connected = unsafe { ConnectNamedPipe(instance.raw, &mut overlapped) };
        if connected == 0 {
            let error = unsafe { GetLastError() };
            match error {
                ERROR_PIPE_CONNECTED => {}
                ERROR_IO_PENDING => {
                    let handles = [connect_event.0, self.stop_event.0];
                    let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                    if wait == WAIT_OBJECT_0 + 1 || !self.running.load(Ordering::SeqCst) {
                        unsafe {
                            let _ = CancelIoEx(instance.raw, &overlapped);
                            let mut transferred = 0;
                            let _ =
                                GetOverlappedResult(instance.raw, &overlapped, &mut transferred, 1);
                        }
                        return Ok(None);
                    }
                    if wait != WAIT_OBJECT_0 {
                        let error = io::Error::last_os_error();
                        unsafe {
                            let _ = CancelIoEx(instance.raw, &overlapped);
                            let mut transferred = 0;
                            let _ =
                                GetOverlappedResult(instance.raw, &overlapped, &mut transferred, 1);
                        }
                        return Err(error);
                    }
                    let mut transferred = 0u32;
                    let ok = unsafe {
                        GetOverlappedResult(instance.raw, &overlapped, &mut transferred, 0)
                    };
                    if ok == 0 {
                        let err = unsafe { GetLastError() };
                        if !self.running.load(Ordering::SeqCst) || err == ERROR_OPERATION_ABORTED {
                            return Ok(None);
                        }
                        return Err(io::Error::from_raw_os_error(err as i32));
                    }
                }
                ERROR_NO_DATA => {
                    // Client connected and immediately closed before we read; spin next instance.
                    return Ok(None);
                }
                _ => {
                    if !self.running.load(Ordering::SeqCst) {
                        return Ok(None);
                    }
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
            }
        }
        if !self.running.load(Ordering::SeqCst) {
            return Ok(None);
        }

        // Pre-create the next pipe instance before returning so concurrent clients never hit NotFound.
        if let Ok(next) = create_pipe_instance(self.endpoint.name(), false) {
            *self.next_instance.lock().unwrap() = Some(next);
        }

        let pid = pipe_client_pid(instance.raw).unwrap_or(0);
        let io_event = EventHandle::new_manual_reset()?;
        Ok(Some(LocalConnection {
            handle: Arc::new(instance),
            event: io_event,
            pid,
        }))
    }

    pub fn wake(&self) {
        self.running.store(false, Ordering::SeqCst);
        unsafe {
            let _ = SetEvent(self.stop_event.0);
        }
        // Drop any pre-created spare pipe instance immediately.
        let _ = self.next_instance.lock().unwrap().take();
    }
}

struct OwnerSecurity {
    _acl_buffer: Vec<u8>,
    _sid_buffer: Vec<u8>,
    descriptor: Box<SECURITY_DESCRIPTOR>,
}

impl OwnerSecurity {
    fn current_user() -> Option<Self> {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut length = 0u32;
        unsafe {
            let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut length);
        }
        if length == 0 {
            unsafe {
                let _ = CloseHandle(token);
            }
            return None;
        }
        let mut sid_buffer = vec![0u8; length as usize];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                sid_buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        };
        unsafe {
            let _ = CloseHandle(token);
        }
        if ok == 0 {
            return None;
        }
        let token_user = unsafe { &*(sid_buffer.as_ptr() as *const TOKEN_USER) };
        let sid = token_user.User.Sid;
        if sid.is_null() {
            return None;
        }
        let sid_len = unsafe { GetLengthSid(sid) };
        if sid_len == 0 {
            return None;
        }

        let acl_len = (std::mem::size_of::<ACL>() + 32 + sid_len as usize).next_multiple_of(8);
        let mut acl_buffer = vec![0u8; acl_len];
        let acl_ptr = acl_buffer.as_mut_ptr() as *mut ACL;
        if unsafe { InitializeAcl(acl_ptr, acl_len as u32, ACL_REVISION) } == 0 {
            return None;
        }
        if unsafe { AddAccessAllowedAce(acl_ptr, ACL_REVISION, GENERIC_ALL, sid) } == 0 {
            return None;
        }

        let mut descriptor = Box::new(unsafe { std::mem::zeroed::<SECURITY_DESCRIPTOR>() });
        if unsafe {
            InitializeSecurityDescriptor(
                (&mut *descriptor) as *mut SECURITY_DESCRIPTOR as *mut c_void,
                SECURITY_DESCRIPTOR_REVISION,
            )
        } == 0
        {
            return None;
        }
        if unsafe {
            SetSecurityDescriptorDacl(
                (&mut *descriptor) as *mut SECURITY_DESCRIPTOR as *mut c_void,
                1,
                acl_ptr,
                0,
            )
        } == 0
        {
            return None;
        }
        Some(Self {
            _acl_buffer: acl_buffer,
            _sid_buffer: sid_buffer,
            descriptor,
        })
    }

    fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: (&mut *self.descriptor) as *mut SECURITY_DESCRIPTOR
                as *mut c_void,
            bInheritHandle: 0,
        }
    }
}

fn create_pipe_instance(endpoint_name: &str, first_instance: bool) -> io::Result<PipeHandle> {
    let name = wide(endpoint_name);
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

    let mut owner_security = OwnerSecurity::current_user();
    let attrs_ptr = match owner_security.as_mut() {
        Some(sec) => {
            let attrs = Box::new(sec.attributes());
            Box::into_raw(attrs)
        }
        None => std::ptr::null_mut(),
    };
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            attrs_ptr,
        )
    };
    if !attrs_ptr.is_null() {
        unsafe {
            drop(Box::from_raw(attrs_ptr));
        }
    }
    if handle == INVALID_HANDLE_VALUE {
        let err = unsafe { GetLastError() };
        if first_instance && (err == ERROR_ACCESS_DENIED || err == ERROR_FILE_NOT_FOUND) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                io::Error::from_raw_os_error(err as i32),
            ));
        }
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    Ok(PipeHandle {
        raw: handle,
        server_side: true,
    })
}

fn map_pipe_read_error(err: u32) -> io::Result<usize> {
    match err {
        ERROR_BROKEN_PIPE
        | ERROR_HANDLE_EOF
        | ERROR_PIPE_NOT_CONNECTED
        | ERROR_NO_DATA
        | ERROR_OPERATION_ABORTED => Ok(0),
        _ => Err(io::Error::from_raw_os_error(err as i32)),
    }
}

fn map_pipe_write_error(err: u32) -> io::Error {
    match err {
        ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA => {
            io::Error::new(io::ErrorKind::BrokenPipe, "named pipe closed")
        }
        _ => io::Error::from_raw_os_error(err as i32),
    }
}

fn pipe_client_pid(handle: HANDLE) -> Option<u32> {
    let mut pid = 0;
    let result = unsafe { GetNamedPipeClientProcessId(handle, &mut pid) };
    (result != 0 && pid > 0).then_some(pid)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
