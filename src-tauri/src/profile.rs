use std::fs::{self, File, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use icu_casemap::CaseMapper;
use icu_normalizer::ComposingNormalizerBorrowed;
use sha2::{Digest, Sha256};

pub const MAX_USERNAME_CHARS: usize = 64;
pub const MAX_USERNAME_BYTES: usize = 256;
const MAX_RAW_BYTES: usize = 1024;

#[derive(Debug, Clone)]
pub struct NormalizedUsername {
    pub display_name: String,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationLookup {
    NotReserved,
    OwnedByCurrentUser,
    OwnedByOtherUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationError {
    NotProvisioned,
    InvalidEntry,
    Unavailable,
}

impl ReservationError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotProvisioned => {
                "Profile reservation storage is not provisioned on this computer. See the README development setup instructions."
            }
            Self::InvalidEntry => "Profile reservation storage is not configured correctly.",
            Self::Unavailable => "Profile reservation storage is unavailable.",
        }
    }
}

pub fn normalize_username(raw: &str) -> Result<NormalizedUsername, &'static str> {
    if raw.len() > MAX_RAW_BYTES {
        return Err("Username is too long.");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a username.");
    }
    if trimmed.chars().count() > MAX_USERNAME_CHARS {
        return Err("Username is too long.");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Username must not contain control characters.");
    }

    let nfkc = ComposingNormalizerBorrowed::new_nfkc().normalize(trimmed);
    let folded = CaseMapper::new().fold_string(nfkc.as_ref());
    let normalized = ComposingNormalizerBorrowed::new_nfkc()
        .normalize(folded.as_ref())
        .trim()
        .to_string();

    if normalized.is_empty() {
        return Err("Enter a username.");
    }
    if normalized.chars().any(char::is_control) {
        return Err("Username must not contain control characters.");
    }
    if normalized.chars().count() > MAX_USERNAME_CHARS
        || normalized.len() > MAX_USERNAME_BYTES
    {
        return Err("Username is too long.");
    }

    let digest = digest_username(&normalized);
    Ok(NormalizedUsername {
        display_name: trimmed.to_string(),
        digest,
    })
}

fn digest_username(normalized: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"interview_monk:profile:v1\0");
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(output, "{:02x}", byte);
    }
    output
}

pub fn lookup_reservation(
    app_id: &str,
    digest: &str,
) -> Result<ReservationLookup, ReservationError> {
    let directory = reservations_directory(app_id)?;
    ensure_storage_directory(&directory)?;
    let path = directory.join(digest);

    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(ReservationLookup::NotReserved)
        }
        Err(_) => return Err(ReservationError::Unavailable),
    };
    if !metadata_is_plain_file(&metadata) {
        return Err(ReservationError::InvalidEntry);
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        let current_uid = unsafe { libc::geteuid() };
        if metadata.uid() != current_uid {
            return Ok(ReservationLookup::OwnedByOtherUser);
        }
    }

    let file = match open_existing(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(ReservationLookup::NotReserved)
        }
        Err(error) if is_link_error(&error) => return Err(ReservationError::InvalidEntry),
        Err(_) => return Err(ReservationError::Unavailable),
    };
    let file_metadata = file.metadata().map_err(|_| ReservationError::Unavailable)?;
    if !metadata_is_plain_file(&file_metadata) {
        return Err(ReservationError::InvalidEntry);
    }
    if !file_is_singly_linked(&file)? {
        return Err(ReservationError::InvalidEntry);
    }
    let owned = file_owned_by_current_user(&file)?;
    Ok(if owned {
        ReservationLookup::OwnedByCurrentUser
    } else {
        ReservationLookup::OwnedByOtherUser
    })
}

pub fn reserve_profile_name(
    app_id: &str,
    digest: &str,
) -> Result<ReservationLookup, ReservationError> {
    let directory = reservations_directory(app_id)?;
    ensure_storage_directory(&directory)?;
    let path = directory.join(digest);

    match lookup_reservation(app_id, digest)? {
        ReservationLookup::NotReserved => {}
        other => return Ok(other),
    }

    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    apply_no_follow_flags(&mut options);

    match options.open(&path) {
        Ok(file) => {
            let metadata = file.metadata().map_err(|_| ReservationError::Unavailable)?;
            if !metadata_is_plain_file(&metadata) {
                return Err(ReservationError::InvalidEntry);
            }
            if !file_is_singly_linked(&file)? {
                return Err(ReservationError::InvalidEntry);
            }
            match file_owned_by_current_user(&file)? {
                true => Ok(ReservationLookup::OwnedByCurrentUser),
                false => Ok(ReservationLookup::OwnedByOtherUser),
            }
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            match lookup_reservation(app_id, digest)? {
                ReservationLookup::NotReserved => Err(ReservationError::Unavailable),
                other => Ok(other),
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Err(ReservationError::NotProvisioned)
        }
        Err(_) => Err(ReservationError::Unavailable),
    }
}

fn open_existing(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    apply_no_follow_flags(&mut options);
    options.open(path)
}

#[cfg(target_os = "windows")]
fn apply_no_follow_flags(options: &mut OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
}

#[cfg(target_os = "macos")]
fn apply_no_follow_flags(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(libc::O_NOFOLLOW);
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn apply_no_follow_flags(_options: &mut OpenOptions) {}

#[cfg(target_os = "windows")]
fn is_link_error(_error: &std::io::Error) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn is_link_error(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn is_link_error(_error: &std::io::Error) -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn reservations_directory(app_id: &str) -> Result<PathBuf, ReservationError> {
    use std::ffi::c_void;
    use windows::Win32::System::Com::CoTaskMemFree;
    #[cfg(feature = "portable")]
    use windows::Win32::UI::Shell::FOLDERID_LocalAppData as profile_root;
    #[cfg(not(feature = "portable"))]
    use windows::Win32::UI::Shell::FOLDERID_ProgramData as profile_root;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    let raw = match unsafe {
        SHGetKnownFolderPath(&profile_root, KF_FLAG_DEFAULT, None)
    } {
        Ok(path) => path,
        Err(_) => return Err(ReservationError::Unavailable),
    };
    let text = unsafe { raw.to_string() };
    unsafe {
        CoTaskMemFree(Some(raw.0 as *const c_void));
    }
    let base = PathBuf::from(text.map_err(|_| ReservationError::Unavailable)?);
    let directory = base.join(app_id).join("profiles");
    // The one-click build uses per-user storage without machine-wide provisioning.
    #[cfg(feature = "portable")]
    fs::create_dir_all(&directory).map_err(|_| ReservationError::Unavailable)?;
    Ok(directory)
}

#[cfg(target_os = "macos")]
pub fn reservations_directory(app_id: &str) -> Result<PathBuf, ReservationError> {
    Ok(PathBuf::from("/Library/Application Support")
        .join(app_id)
        .join("profiles"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn reservations_directory(_app_id: &str) -> Result<PathBuf, ReservationError> {
    Err(ReservationError::Unavailable)
}

#[cfg(target_os = "windows")]
fn metadata_is_plain_file(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let attributes = metadata.file_attributes();
    (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
        && (attributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0
        && metadata.is_file()
}

#[cfg(target_os = "macos")]
fn metadata_is_plain_file(metadata: &Metadata) -> bool {
    metadata.file_type().is_file() && !metadata.file_type().is_symlink()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn metadata_is_plain_file(metadata: &Metadata) -> bool {
    metadata.is_file()
}

#[cfg(target_os = "windows")]
fn ensure_storage_directory(directory: &Path) -> Result<(), ReservationError> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(ReservationError::NotProvisioned)
        }
        Err(_) => return Err(ReservationError::Unavailable),
    };
    let attributes = metadata.file_attributes();
    if (attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || (attributes & FILE_ATTRIBUTE_DIRECTORY.0) == 0
        || !metadata.is_dir()
    {
        return Err(ReservationError::InvalidEntry);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn ensure_storage_directory(directory: &Path) -> Result<(), ReservationError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(ReservationError::NotProvisioned)
        }
        Err(_) => return Err(ReservationError::Unavailable),
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || (metadata.mode() & 0o1000) == 0
    {
        return Err(ReservationError::InvalidEntry);
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn ensure_storage_directory(_directory: &Path) -> Result<(), ReservationError> {
    Err(ReservationError::Unavailable)
}

#[cfg(target_os = "windows")]
fn file_is_singly_linked(file: &File) -> Result<bool, ReservationError> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    unsafe {
        let handle = HANDLE(file.as_raw_handle() as *mut c_void);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        GetFileInformationByHandle(handle, &mut info)
            .map_err(|_| ReservationError::Unavailable)?;
        Ok(info.nNumberOfLinks == 1)
    }
}

#[cfg(target_os = "macos")]
fn file_is_singly_linked(file: &File) -> Result<bool, ReservationError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().map_err(|_| ReservationError::Unavailable)?;
    Ok(metadata.nlink() == 1)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn file_is_singly_linked(_file: &File) -> Result<bool, ReservationError> {
    Err(ReservationError::Unavailable)
}

#[cfg(target_os = "windows")]
fn file_owned_by_current_user(file: &File) -> Result<bool, ReservationError> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE(std::ptr::null_mut());
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return Err(ReservationError::Unavailable);
        }

        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return Err(ReservationError::Unavailable);
        }
        let words = (needed as usize + size_of::<usize>() - 1) / size_of::<usize>();
        let mut token_buffer = vec![0usize; words];
        if GetTokenInformation(
            token,
            TokenUser,
            Some(token_buffer.as_mut_ptr() as *mut c_void),
            needed,
            &mut needed,
        )
        .is_err()
        {
            let _ = CloseHandle(token);
            return Err(ReservationError::Unavailable);
        }
        let token_user = &*(token_buffer.as_ptr() as *const TOKEN_USER);
        let token_sid = token_user.User.Sid;

        let raw_handle = HANDLE(file.as_raw_handle() as *mut c_void);
        let mut owner_sid = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let status = GetSecurityInfo(
            raw_handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner_sid as *mut PSID),
            None,
            None,
            None,
            Some(&mut descriptor as *mut PSECURITY_DESCRIPTOR),
        );

        let result = if status.0 != 0 || owner_sid.is_invalid() {
            Err(ReservationError::Unavailable)
        } else {
            Ok(EqualSid(owner_sid, token_sid).is_ok())
        };

        if !descriptor.is_invalid() {
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        }
        let _ = CloseHandle(token);
        result
    }
}

#[cfg(target_os = "macos")]
fn file_owned_by_current_user(file: &File) -> Result<bool, ReservationError> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().map_err(|_| ReservationError::Unavailable)?;
    let current_uid = unsafe { libc::geteuid() };
    Ok(metadata.uid() == current_uid)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn file_owned_by_current_user(_file: &File) -> Result<bool, ReservationError> {
    Err(ReservationError::Unavailable)
}

#[cfg(all(test, windows, feature = "portable"))]
mod portable_tests {
    use super::*;
    use crate::vault::{self, CredentialService};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn first_run_creates_profile_and_reads_empty_vault_without_provisioning() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let app = format!("interview-monk-test-{}-{nonce}", std::process::id());
        let user = normalize_username("Demo User").unwrap();
        let directory = reservations_directory(&app).unwrap();
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        assert_eq!(directory, local.join(&app).join("profiles"));
        assert_eq!(
            lookup_reservation(&app, &user.digest),
            Ok(ReservationLookup::NotReserved)
        );
        assert_eq!(
            reserve_profile_name(&app, &user.digest),
            Ok(ReservationLookup::OwnedByCurrentUser)
        );
        assert_eq!(
            lookup_reservation(&app, &user.digest),
            Ok(ReservationLookup::OwnedByCurrentUser)
        );
        for service in [
            CredentialService::Gemini,
            CredentialService::OpenRouter,
            CredentialService::Deepgram,
        ] {
            assert_eq!(vault::has_secret(&app, &user.digest, service), Ok(false));
        }
        fs::remove_file(directory.join(&user.digest)).unwrap();
        fs::remove_dir(&directory).unwrap();
        fs::remove_dir(local.join(app)).unwrap();
    }
}
