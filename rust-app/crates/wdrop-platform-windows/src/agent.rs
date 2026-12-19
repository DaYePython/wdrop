use std::{
    collections::HashMap,
    ffi::c_void,
    path::{Path, PathBuf},
    sync::Mutex,
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use wdrop_agent::{
    IdentityStrength, PeerIdentity, is_process_launcher, is_shared_runtime_name,
    normalize_interpreter_name, resolve_script_identity,
};
use wdrop_agent_ipc::{LocalConnection, PeerAuthorizer};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, FILETIME, HANDLE, HWND},
    Security::{
        Cryptography::{
            CERT_CONTEXT, CERT_FIND_SUBJECT_CERT, CERT_INFO, CERT_NAME_SIMPLE_DISPLAY_TYPE,
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_BINARY,
            CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_INFO, CMSG_SIGNER_INFO_PARAM, CertCloseStore,
            CertFindCertificateInStore, CertFreeCertificateContext, CertGetNameStringW,
            CryptMsgClose, CryptMsgGetParam, CryptQueryObject, PKCS_7_ASN_ENCODING,
            X509_ASN_ENCODING,
        },
        EqualSid, GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
            WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
            WTD_UI_NONE, WinVerifyTrust,
        },
    },
    Storage::Packaging::Appx::GetPackageFamilyName,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    },
};

pub struct WindowsAgentAuthorizer {
    system: Mutex<System>,
}

impl Default for WindowsAgentAuthorizer {
    fn default() -> Self {
        Self {
            system: Mutex::new(System::new()),
        }
    }
}

impl WindowsAgentAuthorizer {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PeerAuthorizer<PeerIdentity> for WindowsAgentAuthorizer {
    fn authorize(&self, connection: &LocalConnection) -> Option<PeerIdentity> {
        let helper_pid = connection.client_pid()?;
        let helper_path = process_path(helper_pid)?;
        let expected = wdrop_agent::helper_path()?;
        if canonical_lower(&helper_path) != canonical_lower(&expected) {
            return None;
        }
        if !same_user(helper_pid) {
            return None;
        }
        let processes = process_table();
        let helper = *processes.get(&helper_pid)?;
        let mut child = helper;
        let mut chain = vec![child];

        for _ in 0..8 {
            let parent = *processes.get(&child.parent)?;
            // Reject PID-reuse cycles where a parent appears newer than its child.
            if parent.created > 0 && child.created > 0 && parent.created > child.created {
                return None;
            }
            chain.push(parent);
            let path = process_path(parent.pid)?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if is_process_launcher(name) {
                child = parent;
                continue;
            }
            let verified = || verify_chain_generations(&chain);
            if is_shared_runtime_name(name) {
                let interpreter = normalize_interpreter_name(name);
                let script = self.inspect_script(parent.pid, &interpreter);
                return verified().then(|| {
                    PeerIdentity::for_runtime(
                        &path,
                        interpreter,
                        script,
                        helper_pid,
                        helper.created,
                    )
                });
            }

            if let Some(pkg) = process_package_family(parent.pid) {
                return verified().then(|| PeerIdentity {
                    key: format!("pkg:{pkg}"),
                    strength: IdentityStrength::VerifiedPackage,
                    signing_identifier: None,
                    package_identity: Some(pkg),
                    executable_path: path.to_string_lossy().into_owned(),
                    script_path: None,
                    session: None,
                });
            }

            if let Some(signer) = authenticode_signer(&path) {
                let exe_stem = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("app")
                    .to_ascii_lowercase();
                let id = format!("{signer}:{exe_stem}");
                return verified().then(|| PeerIdentity {
                    key: format!("authenticode:{id}"),
                    strength: IdentityStrength::VerifiedSignature,
                    signing_identifier: Some(id),
                    package_identity: None,
                    executable_path: path.to_string_lossy().into_owned(),
                    script_path: None,
                    session: None,
                });
            }

            return verified().then(|| PeerIdentity {
                key: format!("path:{}", path.to_string_lossy()),
                strength: IdentityStrength::UnverifiedPath,
                signing_identifier: None,
                package_identity: None,
                executable_path: path.to_string_lossy().into_owned(),
                script_path: None,
                session: None,
            });
        }
        None
    }
}

impl WindowsAgentAuthorizer {
    fn inspect_script(&self, pid: u32, interpreter: &str) -> Option<PathBuf> {
        let sys_pid = sysinfo::Pid::from_u32(pid);
        let mut system = self.system.lock().unwrap();
        let refresh = ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_cwd(UpdateKind::Always);
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[sys_pid]), true, refresh);
        let proc_info = system.process(sys_pid)?;
        let argv: Vec<String> = proc_info
            .cmd()
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let env_pairs: Vec<(String, String)> = proc_info
            .environ()
            .iter()
            .filter_map(|entry| {
                let text = entry.to_string_lossy();
                let (k, v) = text.split_once('=')?;
                Some((k.to_owned(), v.to_owned()))
            })
            .collect();
        resolve_script_identity(interpreter, &argv, &env_pairs, proc_info.cwd())
    }
}

#[derive(Clone, Copy)]
struct ProcessEntry {
    pid: u32,
    parent: u32,
    created: u64,
}

fn verify_chain_generations(chain: &[ProcessEntry]) -> bool {
    chain
        .iter()
        .all(|entry| entry.created > 0 && process_created(entry.pid) == Some(entry.created))
}

fn process_table() -> HashMap<u32, ProcessEntry> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return HashMap::new();
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let mut processes = HashMap::new();
    let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while ok {
        let pid = entry.th32ProcessID;
        if pid > 4 {
            processes.insert(
                pid,
                ProcessEntry {
                    pid,
                    parent: entry.th32ParentProcessID,
                    created: process_created(pid).unwrap_or(0),
                },
            );
        }
        ok = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    processes
}

fn process_path(pid: u32) -> Option<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 32 * 1024];
    let mut size = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buffer[..size as usize],
    )))
}

fn process_created(pid: u32) -> Option<u64> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    unsafe { CloseHandle(handle) };
    (ok != 0).then_some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
}

fn process_package_family(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut len = 0u32;
    unsafe {
        let _ = GetPackageFamilyName(handle, &mut len, std::ptr::null_mut());
    }
    if len == 0 {
        unsafe { CloseHandle(handle) };
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    let rc = unsafe { GetPackageFamilyName(handle, &mut len, buf.as_mut_ptr()) };
    unsafe { CloseHandle(handle) };
    if rc != ERROR_SUCCESS || len == 0 {
        return None;
    }
    let trimmed = buf
        .iter()
        .position(|&c| c == 0)
        .map_or(&buf[..], |end| &buf[..end]);
    let name = String::from_utf16_lossy(trimmed).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn authenticode_signer(path: &Path) -> Option<String> {
    let wide_path: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide_path.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: std::ptr::null_mut(),
        pSIPClientData: std::ptr::null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: std::ptr::null_mut(),
        pwszURLReference: std::ptr::null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: std::ptr::null_mut(),
    };
    let mut action_guid = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut() as HWND,
            &mut action_guid,
            (&mut trust_data) as *mut WINTRUST_DATA as *mut c_void,
        )
    };
    trust_data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            std::ptr::null_mut() as HWND,
            &mut action_guid,
            (&mut trust_data) as *mut WINTRUST_DATA as *mut c_void,
        );
    }
    if status != 0 {
        return None;
    }

    // Extract signer display name from embedded PKCS#7 certificate.
    let mut encoding = 0u32;
    let mut content_type = 0u32;
    let mut format_type = 0u32;
    let mut store = std::ptr::null_mut();
    let mut msg = std::ptr::null_mut();
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            wide_path.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            &mut encoding,
            &mut content_type,
            &mut format_type,
            &mut store,
            &mut msg,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let subject = extract_signer_display_name(store, msg);
    if !msg.is_null() {
        unsafe {
            let _ = CryptMsgClose(msg);
        }
    }
    if !store.is_null() {
        unsafe {
            let _ = CertCloseStore(store, 0);
        }
    }
    subject
}

fn extract_signer_display_name(store: *mut c_void, msg: *mut c_void) -> Option<String> {
    if store.is_null() || msg.is_null() {
        return None;
    }
    let mut size = 0u32;
    if unsafe {
        CryptMsgGetParam(
            msg,
            CMSG_SIGNER_INFO_PARAM,
            0,
            std::ptr::null_mut(),
            &mut size,
        )
    } == 0
        || size == 0
    {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe {
        CryptMsgGetParam(
            msg,
            CMSG_SIGNER_INFO_PARAM,
            0,
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    } == 0
    {
        return None;
    }
    let signer = unsafe { &*(buf.as_ptr() as *const CMSG_SIGNER_INFO) };
    let mut cert_info: CERT_INFO = unsafe { std::mem::zeroed() };
    cert_info.Issuer = signer.Issuer;
    cert_info.SerialNumber = signer.SerialNumber;

    let cert: *const CERT_CONTEXT = unsafe {
        CertFindCertificateInStore(
            store,
            X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
            0,
            CERT_FIND_SUBJECT_CERT,
            (&cert_info) as *const CERT_INFO as *const c_void,
            std::ptr::null(),
        )
    };
    if cert.is_null() {
        return None;
    }
    let mut name_buf = vec![0u16; 256];
    let chars = unsafe {
        CertGetNameStringW(
            cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            name_buf.as_mut_ptr(),
            name_buf.len() as u32,
        )
    };
    unsafe {
        let _ = CertFreeCertificateContext(cert);
    }
    if chars <= 1 {
        return None;
    }
    let display = String::from_utf16_lossy(&name_buf[..(chars as usize - 1)])
        .trim()
        .to_owned();
    (!display.is_empty()).then_some(display)
}

fn same_user(pid: u32) -> bool {
    let Some(current) = process_user(unsafe { GetCurrentProcess() }) else {
        return false;
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let peer = process_user(handle);
    unsafe { CloseHandle(handle) };
    peer.is_some_and(|peer| unsafe {
        EqualSid(
            current.as_ptr() as *mut c_void,
            peer.as_ptr() as *mut c_void,
        ) != 0
    })
}

fn process_user(process: HANDLE) -> Option<Vec<u8>> {
    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let mut length = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut length);
    }
    if length == 0 {
        unsafe { CloseHandle(token) };
        return None;
    }
    let mut buffer = vec![0u8; length as usize];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut c_void,
            length,
            &mut length,
        )
    };
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return None;
    }
    let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
    let sid = user.User.Sid;
    if sid.is_null() {
        return None;
    }
    let size = unsafe { GetLengthSid(sid) };
    if size == 0 {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(sid as *const u8, size as usize) }.to_vec())
}

fn canonical_lower(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let raw = resolved.to_string_lossy();
    raw.strip_prefix(r"\\?\")
        .unwrap_or(&raw)
        .replace('/', "\\")
        .to_ascii_lowercase()
}
