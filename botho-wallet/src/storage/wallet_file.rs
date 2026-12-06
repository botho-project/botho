//! Publish complete encrypted wallet files with private permissions.

use anyhow::{anyhow, Result};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(crate) fn publish(path: &Path, bytes: &[u8], overwrite: bool) -> Result<()> {
    // Create parent directory if needed
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    write_private(&wallet_save_path(path)?, overwrite, |file| {
        file.write_all(bytes)?;
        Ok(())
    })
}

/// Create a private export without following or replacing an existing
/// destination.
#[cfg(feature = "pq")]
pub(crate) fn write_private_new(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    write_private(path, false, write)
}

pub(super) fn write_private(
    destination: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    let directory = destination
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (file, staged) = create_private_file(directory)?.into_parts();
    {
        // Close the exclusive Windows handle before either rename or error cleanup.
        let mut writer = file;
        #[cfg(windows)]
        set_private_wallet_acl(&writer)?;
        write(&mut writer)?;
        writer.sync_all()?;
    }
    let result = if overwrite {
        staged.persist(destination)
    } else {
        staged.persist_noclobber(destination)
    };
    // Drop the temporary path on failure even if the caller retains the error.
    result.map_err(|err| err.error)?;
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|parent| parent.sync_all())
        .map_err(|err| anyhow!("File published, but the directory sync failed: {err}"))?;

    Ok(())
}

/// Keep configured wallet links pointing at the same destination across saves.
fn wallet_save_path(path: &Path) -> Result<PathBuf> {
    let mut destination = path.to_owned();
    for _ in 0..=40 {
        match fs::symlink_metadata(&destination) {
            Ok(meta) if meta.is_symlink() => {
                let target = fs::read_link(&destination)?;
                destination.pop();
                destination.push(target);
            }
            Ok(meta) if meta.is_file() => {
                // Preserve the existing file's write-access check without truncation.
                fs::OpenOptions::new().write(true).open(&destination)?;
                return Ok(destination);
            }
            Ok(_) => return Err(anyhow!("Wallet path must refer to a regular file")),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(destination),
            Err(err) => return Err(err.into()),
        }
    }
    Err(anyhow!("Too many symbolic links in wallet path"))
}

#[cfg(not(windows))]
fn create_private_file(directory: &Path) -> Result<tempfile::NamedTempFile> {
    // NamedTempFile creates files with owner-only permissions on Unix.
    #[cfg(not(unix))]
    tracing::warn!("Unable to set restrictive file permissions on this platform");
    Ok(tempfile::NamedTempFile::new_in(directory)?)
}

#[cfg(windows)]
fn create_private_file(directory: &Path) -> Result<tempfile::NamedTempFile> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE},
        Storage::FileSystem::WRITE_DAC,
    };

    // Exclude other readers and writers while setting permissions on the empty
    // file.
    Ok(tempfile::Builder::new().make_in(directory, |path| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .access_mode((GENERIC_READ | GENERIC_WRITE).0 | WRITE_DAC.0)
            .share_mode(0)
            .create_new(true)
            .open(path)
    })?)
}

#[cfg(windows)]
fn set_private_wallet_acl(file: &fs::File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::{
        core::{Owned, PWSTR},
        Win32::{
            Foundation::{HANDLE, HLOCAL},
            Security::{
                Authorization::{
                    SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W, SET_ACCESS,
                    SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
                },
                GetTokenInformation, TokenUser, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
                PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
                TOKEN_USER,
            },
            Storage::FileSystem::{
                GetVolumeInformationByHandleW, DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            },
            System::{
                SystemServices::FILE_PERSISTENT_ACLS,
                Threading::{GetCurrentProcess, OpenProcessToken},
            },
        },
    };

    let file = HANDLE(file.as_raw_handle());
    let mut flags = 0;
    // SAFETY: the file stays open and the call fills the supplied flags.
    unsafe { GetVolumeInformationByHandleW(file, None, None, None, Some(&mut flags), None)? };
    anyhow::ensure!(
        flags & FILE_PERSISTENT_ACLS != 0,
        "The wallet volume cannot store owner-only file permissions"
    );

    // TOKEN_USER is followed by its variable-length SID in this same buffer.
    #[repr(C)]
    #[derive(Default)]
    struct UserInfo {
        user: TOKEN_USER,
        sid: [u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)],
    }
    let mut info = UserInfo::default();
    // SAFETY: the token is owned after OpenProcessToken succeeds. The aligned
    // buffer lives through the ACL construction and can hold the largest SID.
    unsafe {
        let mut handle = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle)?;
        let token = Owned::new(handle);
        let mut length = 0;
        GetTokenInformation(
            *token,
            TokenUser,
            Some((&raw mut info).cast()),
            size_of::<UserInfo>() as u32,
            &mut length,
        )?;
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: (FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0,
        grfAccessMode: SET_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: PWSTR(info.user.User.Sid.0.cast()),
            ..Default::default()
        },
    };
    // SAFETY: SetEntriesInAclW allocates the ACL with LocalAlloc. Its owner
    // frees it after SetSecurityInfo returns. The caller owns the file handle.
    unsafe {
        let mut acl = std::ptr::null_mut();
        SetEntriesInAclW(Some(&[entry]), None, &mut acl).ok()?;
        let _acl_owner = Owned::new(HLOCAL(acl.cast()));
        SetSecurityInfo(
            file,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl),
            None,
        )
        .ok()?;
    }
    Ok(())
}

#[cfg(all(test, unix, feature = "pq"))]
mod export_tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn private_export_preserves_existing_files_and_dangling_links() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watch.toml");
        let write = |file: &mut fs::File| -> Result<()> {
            file.write_all(b"private")?;
            Ok(())
        };
        write_private_new(&path, write).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        assert!(write_private_new(&path, |_| Ok(())).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"private");
        let link = dir.path().join("link");
        let target = dir.path().join("missing");
        symlink(&target, &link).unwrap();
        assert!(write_private_new(&link, write).is_err());
        assert!(!target.exists());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn locked_destination_preserves_the_wallet_and_owner_acl() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.dat");
        publish(&path, b"first", false).unwrap();
        let original = fs::read(&path).unwrap();
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .open(&path)
            .unwrap();
        assert!(publish(&path, b"second", true).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        drop(reader);
        publish(&path, b"second", true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_owner_only(&path);
    }

    #[cfg(feature = "pq")]
    #[test]
    fn new_scanner_exports_have_a_protected_owner_only_acl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watch.toml");
        write_private_new(&path, |file| {
            file.write_all(b"private")?;
            Ok(())
        })
        .unwrap();
        assert_owner_only(&path);
    }

    fn assert_owner_only(path: &Path) {
        // Windows PowerShell exposes the file's DACL through .NET even when
        // the optional Get-Acl cmdlet is unavailable to the test process.
        let status = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"
$ErrorActionPreference = 'Stop'
$acl = [System.IO.File]::GetAccessControl($env:BOTHO_ACL_TEST_FILE)
$rules = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]))
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User
if (!$acl.AreAccessRulesProtected -or $rules.Count -ne 1 -or $rules[0].IsInherited -or
    $rules[0].AccessControlType -ne 'Allow' -or $rules[0].IdentityReference -ne $user) { exit 1 }
"#,
            ])
            .env("BOTHO_ACL_TEST_FILE", path)
            .status()
            .unwrap();
        assert!(status.success());
    }
}
