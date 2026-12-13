//! Per-user DPAPI storage, bound to this installation and its TLS leaf.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
use zeroize::{Zeroize, Zeroizing};

const ERROR: &str = "无法读取或保存 Windows 保护的本机管理凭据。未更改已有账号。";
#[derive(Clone)]
pub(super) struct Vault {
    path: PathBuf,
    binding: [u8; 32],
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

impl Vault {
    pub(super) fn new(directory: &Path, cert: &[u8]) -> Self {
        let key = super::controller::installation_key(directory);
        let binding: [u8; 32] = Sha256::new()
            .chain_update(key)
            .chain_update(cert)
            .finalize()
            .into();
        let path =
            crate::store::data_dir().join(format!("sunshine-{}.dpapi", hex::encode(binding)));
        Self { path, binding }
    }
    fn crypt(&self, bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, String> {
        let mut output = blob(&[]);
        let entropy = blob(&self.binding);
        // DPAPI allocates the output. Copy it before scrubbing and releasing it.
        unsafe {
            let ok = if protect {
                CryptProtectData(
                    &blob(bytes),
                    null(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &blob(bytes),
                    null_mut(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            };
            if ok == 0 || output.pbData.is_null() {
                return Err(ERROR.into());
            }
            let buf = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let copy = Zeroizing::new(buf.to_vec());
            buf.zeroize();
            LocalFree(output.pbData.cast());
            Ok(copy)
        }
    }
    pub(super) fn load(&self) -> Result<Option<Zeroizing<String>>, String> {
        let file = match fs::File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ERROR.into()),
        };
        let mut bytes = Vec::new();
        file.take(8193).read_to_end(&mut bytes).map_err(|_| ERROR)?;
        if bytes.is_empty() || bytes.len() > 8192 {
            return Err(ERROR.into());
        }
        let plain = self.crypt(&bytes, false)?;
        if plain.len() != 32 {
            return Err(ERROR.into());
        }
        Ok(Some(Zeroizing::new(hex::encode(&*plain))))
    }
    // Commit before POST so interruption cannot strand a created account.
    pub(super) fn generate(&self) -> Result<Zeroizing<String>, String> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut bytes = Zeroizing::new([0u8; 32]);
        SystemRandom::new().fill(&mut *bytes).map_err(|_| ERROR)?;
        let protected = self.crypt(&*bytes, true)?;
        let parent = self.path.parent().ok_or(ERROR)?;
        fs::create_dir_all(parent).map_err(|_| ERROR)?;
        let mut f = tempfile::NamedTempFile::new_in(parent).map_err(|_| ERROR)?;
        f.write_all(&protected).map_err(|_| ERROR)?;
        f.as_file().sync_all().map_err(|_| ERROR)?;
        f.persist_noclobber(&self.path).map_err(|_| ERROR)?;
        Ok(Zeroizing::new(hex::encode(&*bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_secret_round_trip_and_no_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let mut vault = Vault {
            path: tmp.path().join("fixture"),
            binding: [1; 32],
        };
        assert!(vault.load().unwrap().is_none());
        let secret = vault.generate().unwrap();
        assert!(vault.generate().is_err());
        assert!(vault.load().unwrap().unwrap() == secret);
        vault.binding[0] = 2;
        assert!(vault.load().is_err());
    }
}
