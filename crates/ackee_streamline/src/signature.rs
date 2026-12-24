//! Whether a Streamline library is NVIDIA's own, checked before it is loaded.
//!
//! NVIDIA signs each library twice: with a certificate Windows trusts, and, nested in that
//! signature, with a key of its own, for a machine whose certificate store cannot be trusted.
//! Its guide asks an application to check both on `sl.interposer.dll`; the interposer then
//! checks every plugin it loads the same way.
//!
//! The signatures say whose a library is, not which build: NVIDIA's guide calls the development
//! builds unsigned, but those of 2.14.16 carry both signatures. [`crate::is_development_build`]
//! tells them apart.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;

use windows::Win32::Foundation::HWND;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::Security::WinTrust::*;
use windows::core::{PCWSTR, PSTR, w};

/// SHA-256 of the public key NVIDIA signs Streamline's libraries with (as the certificate
/// encodes it).
const NVIDIA_KEY_SHA256: [u8; 32] = [
    0x60, 0xe3, 0xf7, 0x50, 0x1c, 0x18, 0xfa, 0x08, 0xbc, 0x72, 0xd9, 0xe8, 0xc0, 0x44, 0x11, 0x9f,
    0x58, 0x08, 0x07, 0x20, 0x26, 0x07, 0x55, 0x4d, 0xfe, 0x4a, 0xef, 0x98, 0x5c, 0x6a, 0x72, 0x57,
];

/// The attribute a nested signature is kept in.
const NESTED_SIGNATURE: &[u8] = b"1.3.6.1.4.1.311.2.4.1";

/// Windows' current policy for strong signatures (`szOID_CERT_STRONG_SIGN_OS_CURRENT`).
const STRONG_SIGNATURE: &std::ffi::CStr = c"1.3.6.1.4.1.311.72.1.1";

const ENCODING: CERT_QUERY_ENCODING_TYPE =
    CERT_QUERY_ENCODING_TYPE(X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0);

/// A library that passed [`verify`], held open so that nothing can write to it or replace it
/// until it has been loaded.
#[derive(Debug)]
pub(crate) struct Verified {
    _file: std::fs::File,
}

/// Checks both of NVIDIA's signatures on the library at `path`, a full path.
pub(crate) fn verify(path: &Path) -> Result<Verified, String> {
    if !path.is_absolute() {
        return Err(format!("{} is not a full path", path.display()));
    }
    const SHARE_READ: u32 = 1;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .open(path)
        .map_err(|error| format!("{} could not be opened: {error}", path.display()))?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    trusted_by_windows(&wide).map_err(|why| format!("{}: {why}", path.display()))?;
    match nested_key_hash(&wide) {
        Some(hash) if hash == NVIDIA_KEY_SHA256 => Ok(Verified { _file: file }),
        Some(_) => Err(format!(
            "{} is signed, but not with NVIDIA's Streamline key",
            path.display()
        )),
        None => Err(format!(
            "{} has no second signature of NVIDIA's (built from source?)",
            path.display()
        )),
    }
}

/// The first signature, against Windows' own certificate store.
fn trusted_by_windows(path: &[u16]) -> Result<(), String> {
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path.as_ptr()),
        ..Default::default()
    };
    let mut strong = CERT_STRONG_SIGN_PARA {
        cbSize: size_of::<CERT_STRONG_SIGN_PARA>() as u32,
        dwInfoChoice: CERT_STRONG_SIGN_OID_INFO_CHOICE,
        ..Default::default()
    };
    strong.Anonymous.pszOID = PSTR(STRONG_SIGNATURE.as_ptr().cast_mut().cast());
    let mut settings = WINTRUST_SIGNATURE_SETTINGS {
        cbStruct: size_of::<WINTRUST_SIGNATURE_SETTINGS>() as u32,
        dwIndex: 0,
        dwFlags: WINTRUST_SIGNATURE_SETTINGS_FLAGS(
            WSS_GET_SECONDARY_SIG_COUNT.0 | WSS_VERIFY_SPECIFIC.0,
        ),
        pCryptoPolicy: &raw mut strong,
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        dwStateAction: WTD_STATEACTION_VERIFY,
        pSignatureSettings: &raw mut settings,
        ..Default::default()
    };
    data.Anonymous.pFile = &raw mut file;
    let mut policy = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: every structure is a live local with its size set, and the path is NUL-terminated.
    let status =
        unsafe { WinVerifyTrust(HWND::default(), &raw mut policy, (&raw mut data).cast()) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: as above; this lets go of the state the first call left in `data`.
    unsafe { WinVerifyTrust(HWND::default(), &raw mut policy, (&raw mut data).cast()) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!(
            "its signature does not verify (WinVerifyTrust {status:#010x})"
        ))
    }
}

/// A decoded signed message, closed when dropped.
struct Message(*mut c_void);

impl Drop for Message {
    fn drop(&mut self) {
        // SAFETY: the handle came from CryptQueryObject or CryptMsgOpenToDecode.
        let _ = unsafe { CryptMsgClose(Some(self.0)) };
    }
}

impl Message {
    /// The message's signer information, whose pointers point into the returned buffer. The
    /// buffer is of `u64`s for the structure's alignment.
    fn signer(&self) -> Option<Vec<u64>> {
        let mut size = 0u32;
        // SAFETY: the message is live; the first call only asks for the size.
        unsafe { CryptMsgGetParam(self.0, CMSG_SIGNER_INFO_PARAM, 0, None, &raw mut size) }.ok()?;
        if (size as usize) < size_of::<CMSG_SIGNER_INFO>() {
            return None;
        }
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer holds at least `size` bytes.
        unsafe {
            CryptMsgGetParam(
                self.0,
                CMSG_SIGNER_INFO_PARAM,
                0,
                Some(buffer.as_mut_ptr().cast()),
                &raw mut size,
            )
        }
        .ok()?;
        Some(buffer)
    }
}

/// A certificate store, closed when dropped.
struct Store(HCERTSTORE);

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the store is open, and nothing borrowed from it is alive.
        let _ = unsafe { CertCloseStore(Some(self.0), 0) };
    }
}

/// SHA-256 of the public key behind the signature nested in the file's own.
fn nested_key_hash(path: &[u16]) -> Option<[u8; 32]> {
    let mut store = HCERTSTORE::default();
    let mut message = std::ptr::null_mut();
    // SAFETY: the path is NUL-terminated and the outputs are live locals.
    unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            path.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            None,
            None,
            None,
            Some(&raw mut store),
            Some(&raw mut message),
            None,
        )
    }
    .ok()?;
    let (_store, message) = (Store(store), Message(message));
    let signer = message.signer()?;
    // SAFETY: the buffer holds a CMSG_SIGNER_INFO, whose attributes point into it.
    let attributes = unsafe {
        let signer = &*signer.as_ptr().cast::<CMSG_SIGNER_INFO>();
        if signer.UnauthAttrs.cAttr == 0 {
            return None;
        }
        std::slice::from_raw_parts(signer.UnauthAttrs.rgAttr, signer.UnauthAttrs.cAttr as usize)
    };
    let nested = attributes.iter().find(|attribute| {
        // SAFETY: an attribute's object id is a NUL-terminated string in the buffer.
        attribute.cValue > 0 && unsafe { attribute.pszObjId.as_bytes() } == NESTED_SIGNATURE
    })?;
    // SAFETY: the attribute has at least one value, a blob in the buffer.
    let blob = unsafe { *nested.rgValue };
    // SAFETY: the blob is `cbData` bytes at `pbData`.
    let bytes = unsafe { std::slice::from_raw_parts(blob.pbData, blob.cbData as usize) };

    // SAFETY: opening a decoder has no preconditions.
    let decoder = unsafe { CryptMsgOpenToDecode(ENCODING.0, 0, 0, None, None, None) };
    if decoder.is_null() {
        return None;
    }
    let decoder = Message(decoder);
    // SAFETY: the decoder is open and is given the whole message at once.
    unsafe { CryptMsgUpdate(decoder.0, Some(bytes), true) }.ok()?;
    let signer = decoder.signer()?;
    // SAFETY: the blob outlives the call, which copies its certificates.
    let store = Store(
        unsafe {
            CertOpenStore(
                CERT_STORE_PROV_PKCS7,
                ENCODING,
                None,
                CERT_OPEN_STORE_FLAGS(0),
                Some((&raw const blob).cast()),
            )
        }
        .ok()?,
    );
    // SAFETY: the buffer holds a CMSG_SIGNER_INFO, alive until the end of this function.
    let signer = unsafe { &*signer.as_ptr().cast::<CMSG_SIGNER_INFO>() };
    let wanted = CERT_INFO {
        Issuer: signer.Issuer,
        SerialNumber: signer.SerialNumber,
        ..Default::default()
    };
    // SAFETY: the store is open and `wanted` names the certificate by issuer and serial number.
    let certificate = unsafe {
        CertFindCertificateInStore(
            store.0,
            ENCODING,
            0,
            CERT_FIND_SUBJECT_CERT,
            Some((&raw const wanted).cast()),
            None,
        )
    };
    if certificate.is_null() {
        return None;
    }
    let mut hash = [0u8; 32];
    let mut size = hash.len() as u32;
    // SAFETY: the certificate is live until it is freed below; the hash's buffer is `size` bytes.
    let hashed = unsafe {
        let key = &(*(*certificate).pCertInfo).SubjectPublicKeyInfo.PublicKey;
        let key = std::slice::from_raw_parts(key.pbData, key.cbData as usize);
        CryptHashCertificate2(
            w!("SHA256"),
            0,
            None,
            Some(key),
            Some(hash.as_mut_ptr()),
            &raw mut size,
        )
    };
    // SAFETY: the certificate came from the store and is freed once.
    let _ = unsafe { CertFreeCertificateContext(Some(certificate)) };
    (hashed.is_ok() && size == 32).then_some(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_that_is_not_nvidias_is_refused() {
        // This test's own executable: a real PE file nobody signed.
        let unsigned = std::env::current_exe().unwrap();
        let why = verify(&unsigned).unwrap_err();
        assert!(why.contains("does not verify"), "{why}");

        let why = verify(Path::new("sl.interposer.dll")).unwrap_err();
        assert!(why.contains("full path"), "{why}");
    }

    /// With `STREAMLINE_SDK`: NVIDIA's library passes, and does not with one byte changed; its
    /// development build says that it is one.
    #[test]
    fn nvidias_release_library_is_accepted_and_a_changed_one_is_not() {
        let Some(sdk) = std::env::var_os("STREAMLINE_SDK") else {
            eprintln!("skipping: STREAMLINE_SDK is not set");
            return;
        };
        let bin = Path::new(&sdk).join("bin/x64");
        let release = bin.join("sl.interposer.dll");
        let wide: Vec<u16> = release.as_os_str().encode_wide().chain([0]).collect();
        eprintln!("key: {:02x?}", nested_key_hash(&wide));
        verify(&release).expect("NVIDIA's release build");
        let development = |path: &Path| crate::is_development_build(&std::fs::read(path).unwrap());
        for file in crate::CORE_FILES {
            assert!(!development(&bin.join(file)), "{file}");
            assert!(development(&bin.join("development").join(file)), "{file}");
        }

        let mut bytes = std::fs::read(&release).unwrap();
        bytes[0x1000] ^= 1;
        let changed =
            std::env::temp_dir().join(format!("ackee-sl-changed-{}.dll", std::process::id()));
        std::fs::write(&changed, bytes).unwrap();
        let result = verify(&changed);
        let _ = std::fs::remove_file(&changed);
        assert!(result.is_err(), "a changed library was accepted");
    }
}
