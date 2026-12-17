use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const MAX_SECRET_BYTES: usize = 2560;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CredentialService {
    #[serde(rename = "deepgram")]
    Deepgram,
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "gemini")]
    Gemini,
}

impl CredentialService {
    pub fn id(self) -> &'static str {
        match self {
            Self::Deepgram => "deepgram",
            Self::OpenRouter => "openrouter",
            Self::Gemini => "gemini",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Deepgram => "Deepgram",
            Self::OpenRouter => "OpenRouter",
            Self::Gemini => "Google Gemini",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultError {
    Unavailable,
    InvalidStoredValue,
}

pub fn has_secret(
    app_id: &str,
    profile_key: &str,
    service: CredentialService,
) -> Result<bool, VaultError> {
    platform::has_secret(app_id, profile_key, service)
}

pub fn read_secret(
    app_id: &str,
    profile_key: &str,
    service: CredentialService,
) -> Result<Option<Zeroizing<String>>, VaultError> {
    platform::read_secret(app_id, profile_key, service)
}

pub fn save_secret(
    app_id: &str,
    profile_key: &str,
    service: CredentialService,
    secret: &str,
) -> Result<(), VaultError> {
    if secret.as_bytes().len() > MAX_SECRET_BYTES {
        return Err(VaultError::Unavailable);
    }
    platform::save_secret(app_id, profile_key, service, secret)
}

pub fn delete_secret(
    app_id: &str,
    profile_key: &str,
    service: CredentialService,
) -> Result<(), VaultError> {
    platform::delete_secret(app_id, profile_key, service)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };
    use zeroize::Zeroizing;

    use super::{CredentialService, VaultError};

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn target_name(app_id: &str, profile_key: &str, service: CredentialService) -> String {
        format!(
            "{}/profile/{}/service/{}",
            app_id,
            profile_key,
            service.id()
        )
    }

    pub fn has_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<bool, VaultError> {
        let target = wide(&target_name(app_id, profile_key, service));
        let mut credential_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        let result = unsafe {
            CredReadW(
                PCWSTR::from_raw(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut credential_ptr,
            )
        };
        match result {
            Ok(()) => {
                if !credential_ptr.is_null() {
                    unsafe {
                        let credential = &mut *credential_ptr;
                        if !credential.CredentialBlob.is_null()
                            && credential.CredentialBlobSize > 0
                        {
                            std::ptr::write_bytes(
                                credential.CredentialBlob,
                                0,
                                credential.CredentialBlobSize as usize,
                            );
                        }
                        CredFree(credential_ptr as *const c_void);
                    }
                }
                Ok(true)
            }
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    pub fn read_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<Option<Zeroizing<String>>, VaultError> {
        let target = wide(&target_name(app_id, profile_key, service));
        let mut credential_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        let result = unsafe {
            CredReadW(
                PCWSTR::from_raw(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut credential_ptr,
            )
        };
        match result {
            Ok(()) => {
                if credential_ptr.is_null() {
                    return Err(VaultError::InvalidStoredValue);
                }
                let mut bytes = Zeroizing::new(Vec::new());
                unsafe {
                    let credential = &mut *credential_ptr;
                    if !credential.CredentialBlob.is_null()
                        && credential.CredentialBlobSize > 0
                    {
                        let slice = std::slice::from_raw_parts(
                            credential.CredentialBlob,
                            credential.CredentialBlobSize as usize,
                        );
                        bytes.extend_from_slice(slice);
                        std::ptr::write_bytes(
                            credential.CredentialBlob,
                            0,
                            credential.CredentialBlobSize as usize,
                        );
                    }
                    CredFree(credential_ptr as *const c_void);
                }
                let text = std::str::from_utf8(bytes.as_slice())
                    .map_err(|_| VaultError::InvalidStoredValue)?
                    .to_string();
                Ok(Some(Zeroizing::new(text)))
            }
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    pub fn save_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
        secret: &str,
    ) -> Result<(), VaultError> {
        let mut target = wide(&target_name(app_id, profile_key, service));
        let mut user = wide(app_id);
        let mut blob = Zeroizing::new(secret.as_bytes().to_vec());

        let mut credential = CREDENTIALW::default();
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = PWSTR(target.as_mut_ptr());
        credential.UserName = PWSTR(user.as_mut_ptr());
        credential.CredentialBlob = blob.as_mut_ptr();
        credential.CredentialBlobSize = blob.len() as u32;
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE;

        unsafe { CredWriteW(&credential, 0) }.map_err(|_| VaultError::Unavailable)
    }

    pub fn delete_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<(), VaultError> {
        let target = wide(&target_name(app_id, profile_key, service));
        let result = unsafe {
            CredDeleteW(
                PCWSTR::from_raw(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
            )
        };
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            Err(_) => Err(VaultError::Unavailable),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::item::{CloudSync, ItemClass, ItemSearchOptions};
    use security_framework::passwords::{
        delete_generic_password_options, generic_password, set_generic_password_options,
        PasswordOptions,
    };
    use security_framework_sys::base::errSecItemNotFound;
    use zeroize::Zeroizing;

    use super::{CredentialService, VaultError};

    fn keychain_service(app_id: &str, service: CredentialService) -> String {
        format!("{}.service.{}", app_id, service.id())
    }

    fn password_options(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> PasswordOptions {
        let mut options = PasswordOptions::new_generic_password(
            &keychain_service(app_id, service),
            profile_key,
        );
        options.set_access_synchronized(Some(false));
        options
    }

    pub fn has_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<bool, VaultError> {
        let service_name = keychain_service(app_id, service);
        let mut options = ItemSearchOptions::new();
        options
            .class(ItemClass::generic_password())
            .service(&service_name)
            .account(profile_key)
            .cloud_sync(CloudSync::MatchSyncNo)
            .load_attributes(true)
            .limit(1i64);
        match options.search() {
            Ok(items) => Ok(!items.is_empty()),
            Err(error) if error.code() == errSecItemNotFound => Ok(false),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    pub fn read_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<Option<Zeroizing<String>>, VaultError> {
        let options = password_options(app_id, profile_key, service);
        match generic_password(options) {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                let text = std::str::from_utf8(bytes.as_slice())
                    .map_err(|_| VaultError::InvalidStoredValue)?
                    .to_string();
                Ok(Some(Zeroizing::new(text)))
            }
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    pub fn save_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
        secret: &str,
    ) -> Result<(), VaultError> {
        let options = password_options(app_id, profile_key, service);
        set_generic_password_options(secret.as_bytes(), options)
            .map_err(|_| VaultError::Unavailable)
    }

    pub fn delete_secret(
        app_id: &str,
        profile_key: &str,
        service: CredentialService,
    ) -> Result<(), VaultError> {
        let options = password_options(app_id, profile_key, service);
        match delete_generic_password_options(options) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == errSecItemNotFound => Ok(()),
            Err(_) => Err(VaultError::Unavailable),
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{CredentialService, VaultError};
    use zeroize::Zeroizing;

    pub fn has_secret(
        _app_id: &str,
        _profile_key: &str,
        _service: CredentialService,
    ) -> Result<bool, VaultError> {
        Err(VaultError::Unavailable)
    }

    pub fn read_secret(
        _app_id: &str,
        _profile_key: &str,
        _service: CredentialService,
    ) -> Result<Option<Zeroizing<String>>, VaultError> {
        Err(VaultError::Unavailable)
    }

    pub fn save_secret(
        _app_id: &str,
        _profile_key: &str,
        _service: CredentialService,
        _secret: &str,
    ) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }

    pub fn delete_secret(
        _app_id: &str,
        _profile_key: &str,
        _service: CredentialService,
    ) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }
}
