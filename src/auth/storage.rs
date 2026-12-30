use color_eyre::eyre::{Context, Result};
use keyring::Entry;

const SERVICE: &str = "engineer-cli";

pub fn load(account: &str) -> Result<Option<String>> {
    let entry = Entry::new(SERVICE, account).context("open keyring entry")?;
    match entry.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("read keyring"),
    }
}

/// The keychain would have shown a dialog asking for permission, and was not allowed to.
#[derive(Debug, thiserror::Error)]
#[error("the keychain asked for permission")]
pub struct PermissionAsked;

/// Runs `f` with the keychain forbidden to show a dialog, so it fails instead of waiting for a person.
fn without_dialog<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(target_os = "macos")]
    let _forbidden =
        security_framework::os::macos::keychain::SecKeychain::disable_user_interaction().ok();
    f()
}

/// With dialogs forbidden, a locked keychain answers `errSecInteractionNotAllowed`, and an item whose access list does not name this build answers `errSecAuthFailed`: both are a dialog a person would have had to answer.
#[cfg(target_os = "macos")]
fn would_have_asked(e: &keyring::Error) -> bool {
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
    const ERR_SEC_AUTH_FAILED: i32 = -25293;
    match e {
        keyring::Error::PlatformFailure(inner) | keyring::Error::NoStorageAccess(inner) => inner
            .downcast_ref::<security_framework::base::Error>()
            .is_some_and(|e| {
                matches!(
                    e.code(),
                    ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_AUTH_FAILED
                )
            }),
        _ => false,
    }
}

#[cfg(not(target_os = "macos"))]
fn would_have_asked(_: &keyring::Error) -> bool {
    false
}

/// `load` with no dialog: where the keychain would ask, it is `PermissionAsked`.
pub fn load_unattended(account: &str) -> Result<Option<String>> {
    let entry = Entry::new(SERVICE, account).context("open keyring entry")?;
    match without_dialog(|| entry.get_password()) {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) if would_have_asked(&e) => Err(PermissionAsked.into()),
        Err(e) => Err(e).context("read keyring"),
    }
}

/// `store` with no dialog.
pub fn store_unattended(account: &str, secret: &str) -> Result<()> {
    let entry = Entry::new(SERVICE, account).context("open keyring entry")?;
    without_dialog(|| entry.set_password(secret)).context("write keyring")
}

pub fn store(account: &str, secret: &str) -> Result<()> {
    let entry = Entry::new(SERVICE, account).context("open keyring entry")?;
    entry.set_password(secret).context("write keyring")
}

pub fn delete(account: &str) -> Result<()> {
    let entry = Entry::new(SERVICE, account).context("open keyring entry")?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e).context("delete keyring"),
    }
}

#[cfg(test)]
mod tests {
    use keyring::credential::CredentialPersistence;

    #[test]
    fn the_credential_store_outlives_the_process() {
        let persistence = keyring::default::default_credential_builder().persistence();
        assert!(
            matches!(persistence, CredentialPersistence::UntilDelete),
            "the store this build uses forgets a credential before it is deleted"
        );
    }
}
